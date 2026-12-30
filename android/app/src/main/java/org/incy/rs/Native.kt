package org.incy.rs

object Native {
    init {
        System.loadLibrary("vpn_android")
    }

    external fun init(dataDir: String): String
    external fun snapshot(): String
    external fun importText(text: String): String
    external fun refreshAll(): String
    external fun refreshSubscription(id: String): String
    external fun removeSubscription(id: String): String
    external fun removeServer(id: String): String
    external fun selectServer(id: String): String
    external fun setBoolSetting(key: String, value: Boolean): String
    external fun clearMessages(): String
    external fun buildConfig(serverId: String): String
    external fun shouldAutoImport(text: String): Boolean
    external fun coreVersion(): String
}
