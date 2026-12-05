// PUT /api/v1/native/master-password — setting or rotating the master password permits new
// client-side pairing over QUIC, so it requires console password re-confirmation.
import { defineEventHandler, readBody } from "h3";
import { confirmPassword } from "../../../../util/confirm";
import { forwardJson } from "../../../../util/forward";

interface MasterPasswordBody {
	password?: string;
	master_password?: string;
	enabled?: boolean;
	max_credential_ttl_secs?: number | null;
	clear_max_ttl?: boolean;
	web_pin_pairing_enabled?: boolean;
}

export default defineEventHandler(async (event) => {
	const body = await readBody<MasterPasswordBody>(event);
	await confirmPassword(event, body?.password);
	const upstream = {
		master_password: body?.master_password || undefined,
		enabled: body?.enabled,
		max_credential_ttl_secs: body?.max_credential_ttl_secs ?? undefined,
		clear_max_ttl: body?.clear_max_ttl ?? false,
		web_pin_pairing_enabled: body?.web_pin_pairing_enabled,
	};
	return forwardJson(event, "/api/v1/native/master-password", "PUT", upstream);
});
