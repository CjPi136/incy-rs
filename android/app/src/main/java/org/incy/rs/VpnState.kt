package org.incy.rs

object VpnState {
    @Volatile var running = false
    @Volatile var pending = false
    @Volatile var lastError: String? = null
    @Volatile var startedAt = 0L
}
