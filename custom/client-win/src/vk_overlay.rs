//! Double-buffered Vulkan RGBA8 surface uploader for `egui` on `pf-presenter`'s `SharedDevice`.
//!
//! Allocates two `VK_FORMAT_R8G8B8A8_UNORM` offscreen images + host-visible staging buffers so
//! one image may remain in flight in `OverlayPipe` while the next frame uploads cleanly under
//! `SharedDevice::queue_lock`.

use anyhow::{anyhow, Context, Result};
use ash::vk;
use pf_presenter::overlay::{OverlayFrame, SharedDevice};
use std::sync::Arc;

struct Slot {
    image: vk::Image,
    image_mem: vk::DeviceMemory,
    view: vk::ImageView,
    staging: vk::Buffer,
    staging_mem: vk::DeviceMemory,
    mapped: *mut u8,
    capacity: usize,
    width: u32,
    height: u32,
    initialized: bool,
}

// SAFETY: `Slot` is owned exclusively by `EguiVkSurface` on the presenter render thread.
unsafe impl Send for Slot {}

/// Double-buffered Vulkan upload ring owned by `PtfEnhancedOverlay`.
pub struct EguiVkSurface {
    device: ash::Device,
    queue: vk::Queue,
    queue_lock: Arc<pf_client_core::video::QueueLock>,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    cmd_pool: vk::CommandPool,
    cmd_buf: vk::CommandBuffer,
    fence: vk::Fence,
    slots: [Option<Slot>; 2],
    next_slot: usize,
}

impl EguiVkSurface {
    pub fn new(shared: &SharedDevice) -> Result<Self> {
        let device = shared.device.clone();
        // SAFETY: `shared.instance` and `shared.physical_device` are live for presenter lifetime.
        let mem_props = unsafe {
            shared
                .instance
                .get_physical_device_memory_properties(shared.physical_device)
        };
        let pool_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(shared.queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        // SAFETY: `device` is live and `pool_info` has valid family index.
        let cmd_pool = unsafe { device.create_command_pool(&pool_info, None) }
            .context("create egui overlay command pool")?;
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(cmd_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        // SAFETY: `cmd_pool` was just created on `device`.
        let cmd_buf = unsafe { device.allocate_command_buffers(&alloc_info) }
            .context("allocate egui overlay command buffer")?[0];
        let fence_info = vk::FenceCreateInfo::default();
        // SAFETY: `device` is live.
        let fence = unsafe { device.create_fence(&fence_info, None) }
            .context("create egui overlay fence")?;

        Ok(Self {
            device,
            queue: shared.queue,
            queue_lock: shared.queue_lock.clone(),
            mem_props,
            cmd_pool,
            cmd_buf,
            fence,
            slots: [None, None],
            next_slot: 0,
        })
    }

    /// Upload premultiplied RGBA8 `pixels` (`width * height * 4` bytes) and return a ready
    /// [`OverlayFrame`] in `VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`.
    pub fn upload(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[u8],
        rects: Vec<vk::Rect2D>,
    ) -> Result<OverlayFrame> {
        let byte_len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        anyhow::ensure!(
            width > 0 && height > 0 && pixels.len() >= byte_len,
            "invalid overlay upload extent"
        );

        let idx = self.next_slot;
        self.next_slot = (self.next_slot + 1) % 2;

        let needs_alloc = self.slots[idx]
            .as_ref()
            .is_none_or(|s| s.width != width || s.height != height);
        if needs_alloc {
            if let Some(old) = self.slots[idx].take() {
                self.destroy_slot(old);
            }
            self.slots[idx] = Some(self.create_slot(width, height)?);
        }

        let mut slot = self.slots[idx].take().expect("slot allocated");
        anyhow::ensure!(slot.capacity >= byte_len, "overlay staging buffer too small");
        // SAFETY: `slot.mapped` points to persistently mapped host-coherent memory of `slot.capacity >= byte_len`.
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), slot.mapped, byte_len);
        }

        let res = self.submit_copy(&mut slot, width, height);
        let image = slot.image;
        let view = slot.view;
        self.slots[idx] = Some(slot);
        res?;
        Ok(OverlayFrame {
            image,
            view,
            format: vk::Format::R8G8B8A8_UNORM,
            width,
            height,
            rects: Some(Arc::from(rects)),
        })
    }

    fn find_memory_type(&self, type_bits: u32, flags: vk::MemoryPropertyFlags) -> Result<u32> {
        for i in 0..self.mem_props.memory_type_count {
            let mt = self.mem_props.memory_types[i as usize];
            if (type_bits & (1 << i)) != 0 && mt.property_flags.contains(flags) {
                return Ok(i);
            }
        }
        Err(anyhow!("no matching Vulkan memory type for flags {flags:?}"))
    }

    fn create_slot(&self, width: u32, height: u32) -> Result<Slot> {
        let capacity = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        let img_info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // SAFETY: `self.device` is live and `img_info` is fully initialized.
        let image = unsafe { self.device.create_image(&img_info, None) }
            .context("create overlay vk::Image")?;
        // SAFETY: `image` was just created on `self.device`.
        let img_req = unsafe { self.device.get_image_memory_requirements(image) };
        let img_type =
            self.find_memory_type(img_req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        let img_alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(img_req.size)
            .memory_type_index(img_type);
        // SAFETY: valid memory type index from physical device properties.
        let image_mem = unsafe { self.device.allocate_memory(&img_alloc, None) }
            .context("alloc overlay image memory")?;
        // SAFETY: freshly allocated memory matching `img_req` bound at offset 0.
        unsafe { self.device.bind_image_memory(image, image_mem, 0) }
            .context("bind overlay image memory")?;

        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            });
        // SAFETY: `image` is bound and live.
        let view = unsafe { self.device.create_image_view(&view_info, None) }
            .context("create overlay image view")?;

        let buf_info = vk::BufferCreateInfo::default()
            .size(capacity as vk::DeviceSize)
            .usage(vk::BufferUsageFlags::TRANSFER_SRC)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: `self.device` is live.
        let staging = unsafe { self.device.create_buffer(&buf_info, None) }
            .context("create overlay staging buffer")?;
        // SAFETY: `staging` was just created on `self.device`.
        let buf_req = unsafe { self.device.get_buffer_memory_requirements(staging) };
        let buf_type = self.find_memory_type(
            buf_req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        let buf_alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(buf_req.size)
            .memory_type_index(buf_type);
        // SAFETY: valid host-visible coherent memory type.
        let staging_mem = unsafe { self.device.allocate_memory(&buf_alloc, None) }
            .context("alloc overlay staging memory")?;
        // SAFETY: freshly allocated memory bound at offset 0.
        unsafe { self.device.bind_buffer_memory(staging, staging_mem, 0) }
            .context("bind overlay staging memory")?;
        // SAFETY: host-visible allocation of size >= `capacity`, persistently mapped until `destroy_slot`.
        let mapped = unsafe {
            self.device.map_memory(
                staging_mem,
                0,
                capacity as vk::DeviceSize,
                vk::MemoryMapFlags::empty(),
            )
        }
        .context("map overlay staging buffer")? as *mut u8;

        Ok(Slot {
            image,
            image_mem,
            view,
            staging,
            staging_mem,
            mapped,
            capacity,
            width,
            height,
            initialized: false,
        })
    }

    fn submit_copy(&self, slot: &mut Slot, width: u32, height: u32) -> Result<()> {
        let old_layout = if slot.initialized {
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
        } else {
            vk::ImageLayout::UNDEFINED
        };
        let subresource = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let to_dst = vk::ImageMemoryBarrier::default()
            .old_layout(old_layout)
            .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(slot.image)
            .subresource_range(subresource)
            .src_access_mask(if slot.initialized {
                vk::AccessFlags::SHADER_READ
            } else {
                vk::AccessFlags::empty()
            })
            .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE);

        let copy = vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .image_extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            });

        let to_read = vk::ImageMemoryBarrier::default()
            .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(slot.image)
            .subresource_range(subresource)
            .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
            .dst_access_mask(vk::AccessFlags::SHADER_READ);

        // SAFETY: `cmd_buf`, `fence`, `slot.image`, and `slot.staging` are live; queue submission is
        // serialized with decode/present via `self.queue_lock.guard()`.
        unsafe {
            self.device
                .reset_command_buffer(self.cmd_buf, vk::CommandBufferResetFlags::empty())?;
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            self.device.begin_command_buffer(self.cmd_buf, &begin)?;
            self.device.cmd_pipeline_barrier(
                self.cmd_buf,
                if slot.initialized {
                    vk::PipelineStageFlags::FRAGMENT_SHADER
                } else {
                    vk::PipelineStageFlags::TOP_OF_PIPE
                },
                vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_dst],
            );
            self.device.cmd_copy_buffer_to_image(
                self.cmd_buf,
                slot.staging,
                slot.image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[copy],
            );
            self.device.cmd_pipeline_barrier(
                self.cmd_buf,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[to_read],
            );
            self.device.end_command_buffer(self.cmd_buf)?;

            self.device.reset_fences(&[self.fence])?;
            let cmd_bufs = [self.cmd_buf];
            let submit = vk::SubmitInfo::default().command_buffers(&cmd_bufs);
            {
                let _guard = self.queue_lock.guard();
                self.device
                    .queue_submit(self.queue, &[submit], self.fence)?;
            }
            self.device.wait_for_fences(&[self.fence], true, u64::MAX)?;
        }
        slot.initialized = true;
        Ok(())
    }

    fn destroy_slot(&self, slot: Slot) {
        // SAFETY: caller ensures device is idle or slot is no longer referenced by any in-flight draw.
        unsafe {
            self.device.unmap_memory(slot.staging_mem);
            self.device.destroy_buffer(slot.staging, None);
            self.device.free_memory(slot.staging_mem, None);
            self.device.destroy_image_view(slot.view, None);
            self.device.destroy_image(slot.image, None);
            self.device.free_memory(slot.image_mem, None);
        }
    }
}

impl Drop for EguiVkSurface {
    fn drop(&mut self) {
        // SAFETY: presenter waits for device idle before dropping the overlay.
        unsafe {
            let _ = self.device.device_wait_idle();
        }
        for i in 0..self.slots.len() {
            if let Some(s) = self.slots[i].take() {
                self.destroy_slot(s);
            }
        }
        // SAFETY: all command buffers and fences belong exclusively to `self`.
        unsafe {
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_command_pool(self.cmd_pool, None);
        }
    }
}
