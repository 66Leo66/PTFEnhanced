package io.unom.punktfunk.custom

/** Only the two Android spellings of our component count as a match. */
internal class KeyboardServices(packageName: String) {
    private val component = "$packageName/$packageName.KeyCaptureService"
    private val short = "$packageName/.KeyCaptureService"
    private fun ours(name: String) = name == component || name == short

    fun enabled(list: String) = list.split(':').any(::ours)

    fun enable(
        repairOnly: Boolean,
        read: () -> String,
        write: (String) -> Boolean,
        settle: () -> Unit
    ): Boolean {
        val before = read()
        if (!enabled(before)) {
            if (repairOnly || read() != before) return false
            val added = if (before.isEmpty()) component else "$before:$component"
            return write(added) && enabled(read())
        }
        if (!repairOnly) return true

        // Let Android unbind just our service. A concurrent change belongs to the user.
        val without = before.split(':').filterNot(::ours).joinToString(":")
        if (read() != before || !write(without)) return false
        settle()
        val current = read()
        if (current != without) return enabled(current)
        return write(before) && enabled(read())
    }
}
