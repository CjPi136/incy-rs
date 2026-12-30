package org.incy.rs

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.HandlerThread
import android.net.VpnService
import android.os.Build
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.Process
import android.util.Log
import io.nekohasekai.libbox.BridgeOptions
import io.nekohasekai.libbox.BridgeSession
import io.nekohasekai.libbox.CommandServer
import io.nekohasekai.libbox.CommandServerHandler
import io.nekohasekai.libbox.ConnectionOwner
import io.nekohasekai.libbox.InterfaceUpdateListener
import io.nekohasekai.libbox.Libbox
import io.nekohasekai.libbox.LocalDNSTransport
import io.nekohasekai.libbox.NetworkInterfaceIterator
import io.nekohasekai.libbox.NeighborUpdateListener
import io.nekohasekai.libbox.OverrideOptions
import io.nekohasekai.libbox.PlatformInterface
import io.nekohasekai.libbox.PlatformUser
import io.nekohasekai.libbox.SetupOptions
import io.nekohasekai.libbox.ShellSession
import io.nekohasekai.libbox.StringIterator
import io.nekohasekai.libbox.SystemProxyStatus
import io.nekohasekai.libbox.WIFIState
import io.nekohasekai.libbox.RoutePrefix
import io.nekohasekai.libbox.RoutePrefixIterator
import io.nekohasekai.libbox.TunOptions
import java.net.InetSocketAddress
import java.net.Socket
import java.net.NetworkInterface as JavaNetworkInterface
import io.nekohasekai.libbox.NetworkInterface as LibboxNetworkInterface

class IncyVpnService : VpnService(), PlatformInterface {
    companion object {
        private const val TAG = "IncyVpn"
        const val ACTION_START = "org.incy.rs.action.START"
        const val ACTION_STOP = "org.incy.rs.action.STOP"
        const val EXTRA_CONFIG = "config"
        private const val CHANNEL_ID = "incy_vpn"
        private const val NOTIFICATION_ID = 1001
        @Volatile
        private var activeInstance: IncyVpnService? = null
        fun protectSocket(socket: Socket): Boolean {
            val service = activeInstance ?: return false
            return runCatching { service.protect(socket) }.getOrDefault(false)
        }
    }

    private var commandServer: CommandServer? = null
    private var tunFd: ParcelFileDescriptor? = null
    private var libboxReady = false
    private val coreLock = Any()
    private var worker: java.util.concurrent.ExecutorService? = null
    private var monitorListener: InterfaceUpdateListener? = null
    private var monitorCallback: ConnectivityManager.NetworkCallback? = null
    private var monitorNetwork: Network? = null
    private val monitorLock = Any()
    private val monitorHandler by lazy {
        Handler(HandlerThread("incy-net").apply { start() }.looper)
    }

    private val commandHandler = object : CommandServerHandler {
        override fun connectSSHAgent(): Int = -1

        override fun getSystemProxyStatus(): SystemProxyStatus =
            SystemProxyStatus().apply {
                available = false
                enabled = false
            }

        override fun serviceReload() {}

        override fun serviceStop() {
            Log.d(TAG, "serviceStop requested by libbox")
            VpnState.running = false
            VpnState.startedAt = 0L
            stopSelf()
        }

        override fun setSystemProxyEnabled(enabled: Boolean) {}

        override fun triggerNativeCrash() {}

        override fun writeDebugMessage(message: String) {
            Log.d(TAG, message)
        }
    }

    override fun onCreate() {
        super.onCreate()
        activeInstance = this
        worker = java.util.concurrent.Executors.newSingleThreadExecutor()
        createNotificationChannel()
        startForeground(NOTIFICATION_ID, buildNotification("Подготовка…"))
    }

    override fun onBind(intent: Intent?): IBinder? = super.onBind(intent)

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                VpnState.pending = false
                worker?.execute { stopVpnSync() }
            }
            ACTION_START -> {
                val config = intent.getStringExtra(EXTRA_CONFIG)
                if (config.isNullOrEmpty()) {
                    VpnState.lastError = "Пустой конфиг"
                    VpnState.pending = false
                    stopVpnSync()
                    return START_NOT_STICKY
                }
                VpnState.pending = true
                VpnState.lastError = null
                updateNotification("Подключение…")
                worker?.execute { startVpn(config) }
            }
            else -> {
                if (!VpnState.running && !VpnState.pending) stopSelf()
            }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        if (activeInstance === this) activeInstance = null
        synchronized(coreLock) {
            cleanupCoreLocked()
        }
        VpnState.running = false
        VpnState.pending = false
        VpnState.startedAt = 0L
        worker?.shutdown()
        super.onDestroy()
    }

    override fun onRevoke() {
        Log.d(TAG, "VPN revoked")
        stopVpnSync()
        super.onRevoke()
    }

    private fun ensureLibbox() {
        if (libboxReady) return
        val options = SetupOptions().apply {
            basePath = filesDir.absolutePath
            workingPath = filesDir.absolutePath
            tempPath = cacheDir.absolutePath
            fixAndroidStack = true
            commandServerListenPort = 0
            logMaxLines = 300
            debug = false
            appVersion = "1.0.0"
            appMarketingVersion = "1.0.0"
            crashReportSource = "incy"
            oomKillerEnabled = false
            oomKillerDisabled = true
            powerReportEnabled = false
        }
        Libbox.setup(options)
        libboxReady = true
    }

    private fun startVpn(config: String) {
        synchronized(coreLock) {
            try {
                ensureLibbox()
                val existing = commandServer
                if (existing == null) {
                    val server = Libbox.newCommandServer(commandHandler, this)
                    commandServer = server
                    server.start()
                    server.startOrReloadService(config, OverrideOptions())
                } else {
                    existing.startOrReloadService(config, OverrideOptions())
                }
                VpnState.running = true
                VpnState.pending = false
                VpnState.startedAt = System.currentTimeMillis()
                VpnState.lastError = null
                updateNotification("VPN подключён")
            } catch (t: Throwable) {
                Log.e(TAG, "startVpn failed", t)
                VpnState.lastError = t.message ?: t.javaClass.simpleName
                VpnState.running = false
                VpnState.pending = false
                VpnState.startedAt = 0L
                cleanupCoreLocked()
                stopForeground(STOP_FOREGROUND_REMOVE)
                stopSelf()
            }
        }
    }

    private fun stopVpnSync() {
        if (activeInstance === this) activeInstance = null
        synchronized(coreLock) {
            cleanupCoreLocked()
        }
        VpnState.running = false
        VpnState.pending = false
        VpnState.startedAt = 0L
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun cleanupCoreLocked() {
        val server = commandServer
        commandServer = null
        try {
            server?.closeService()
        } catch (t: Throwable) {
            Log.w(TAG, "closeService", t)
        }
        try {
            server?.close()
        } catch (t: Throwable) {
            Log.w(TAG, "close server", t)
        }
        try {
            tunFd?.close()
        } catch (t: Throwable) {
            Log.w(TAG, "close tun", t)
        }
        tunFd = null
        closeDefaultInterfaceMonitor(null)
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val nm = getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(
                CHANNEL_ID,
                "VPN",
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = "Статус VPN-подключения"
                setShowBadge(false)
            }
            nm.createNotificationChannel(channel)
        }
    }

    private fun buildNotification(text: String): Notification {
        val intent = Intent(this, MainActivity::class.java)
        val flags = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        } else {
            PendingIntent.FLAG_UPDATE_CURRENT
        }
        val pending = PendingIntent.getActivity(this, 0, intent, flags)
        val builder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return builder
            .setContentTitle("INCY RS")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.ic_lock_lock)
            .setOngoing(true)
            .setContentIntent(pending)
            .build()
    }

    private fun updateNotification(text: String) {
        try {
            val nm = getSystemService(NotificationManager::class.java)
            nm.notify(NOTIFICATION_ID, buildNotification(text))
        } catch (t: Throwable) {
            Log.w(TAG, "notify", t)
        }
    }

    private fun StringIterator.toList(): List<String> {
        val out = ArrayList<String>()
        while (hasNext()) out.add(next())
        return out
    }

    private fun List<String>.toIterator(): StringIterator {
        val values = this
        var index = 0
        return object : StringIterator {
            override fun hasNext(): Boolean = index < values.size
            override fun len(): Int = values.size
            override fun next(): String = values[index++]
        }
    }

    private fun RoutePrefixIterator.toList(): List<RoutePrefix> {
        val out = ArrayList<RoutePrefix>()
        while (hasNext()) out.add(next())
        return out
    }

    override fun usePlatformAutoDetectInterfaceControl(): Boolean = true

    override fun autoDetectInterfaceControl(fd: Int) {
        protect(fd)
    }

    override fun openTun(options: TunOptions): Int {
        if (prepare(this) != null) error("android: missing vpn permission")

        val builder = Builder()
            .setSession("INCY RS")
            .setMtu(if (options.mtu > 0) options.mtu else 9000)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            builder.setMetered(false)
        }

        val inet4 = options.inet4Address.toList()
        val inet6 = options.inet6Address.toList()
        for (addr in inet4) {
            builder.addAddress(addr.address(), addr.prefix())
        }
        for (addr in inet6) {
            builder.addAddress(addr.address(), addr.prefix())
        }

        if (options.autoRoute) {
            val dnsMode = options.dnsMode?.value
            if (dnsMode != Libbox.DNSModeDisabled) {
                val dnsServers = runCatching { options.dnsServerAddress.toList() }.getOrNull().orEmpty()
                for (server in dnsServers) {
                    runCatching { builder.addDnsServer(server) }
                }
            }
            if (inet4.isNotEmpty()) builder.addRoute("0.0.0.0", 0)
            if (inet6.isNotEmpty()) builder.addRoute("::", 0)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                for (addr in options.inet4RouteExcludeAddress.toList()) {
                    runCatching { builder.excludeRoute(android.net.IpPrefix(java.net.InetAddress.getByName(addr.address()), addr.prefix())) }
                }
                for (addr in options.inet6RouteExcludeAddress.toList()) {
                    runCatching { builder.excludeRoute(android.net.IpPrefix(java.net.InetAddress.getByName(addr.address()), addr.prefix())) }
                }
            }
            for (pkg in options.includePackage.toList()) {
                runCatching { builder.addAllowedApplication(pkg) }
            }
            for (pkg in options.excludePackage.toList()) {
                runCatching { builder.addDisallowedApplication(pkg) }
            }
        }

        val pfd = builder.establish()
            ?: error("android: the application is not prepared or is revoked")
        synchronized(coreLock) {
            try {
                tunFd?.close()
            } catch (_: Throwable) {
            }
            tunFd = pfd
        }
        return pfd.fd
    }

    override fun findConnectionOwner(
        ipProtocol: Int,
        sourceAddress: String,
        sourcePort: Int,
        destinationAddress: String,
        destinationPort: Int,
    ): ConnectionOwner {
        val uid = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val cm = getSystemService(ConnectivityManager::class.java)
            val owner = cm.getConnectionOwnerUid(
                ipProtocol,
                InetSocketAddress(sourceAddress, sourcePort),
                InetSocketAddress(destinationAddress, destinationPort),
            )
            if (owner == Process.INVALID_UID) error("android: connection owner not found")
            owner
        } else {
            Libbox.findConnectionOwner(
                ipProtocol,
                sourceAddress,
                sourcePort,
                destinationAddress,
                destinationPort,
            ).userId
        }
        val packages = try {
            packageManager.getPackagesForUid(uid)?.toList() ?: emptyList()
        } catch (_: Throwable) {
            emptyList()
        }
        return ConnectionOwner().apply {
            userId = uid
            userName = packages.firstOrNull() ?: ""
            processPath = ""
            setAndroidPackageNames(packages.toIterator())
        }
    }

    override fun startDefaultInterfaceMonitor(listener: InterfaceUpdateListener?) {
        val cm = getSystemService(ConnectivityManager::class.java)
        synchronized(monitorLock) {
            monitorListener = listener
            monitorCallback?.let {
                runCatching { cm.unregisterNetworkCallback(it) }
            }
            monitorNetwork = null
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    val caps = cm.getNetworkCapabilities(network)
                    if (caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true) return
                    synchronized(monitorLock) {
                        monitorNetwork = network
                    }
                    updateDefaultNetwork(network)
                }

                override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
                    if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return
                    updateDefaultNetwork(network)
                }

                override fun onLost(network: Network) {
                    val current = synchronized(monitorLock) {
                        if (monitorNetwork == network) {
                            monitorNetwork = null
                            true
                        } else {
                            false
                        }
                    }
                    if (current) {
                        synchronized(monitorLock) { monitorListener }?.updateDefaultInterface("", -1, false, false)
                    }
                }
            }
            monitorCallback = callback
            val request = NetworkRequest.Builder()
                .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_RESTRICTED)
                .build()
            try {
                when {
                    Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
                        cm.registerBestMatchingNetworkCallback(request, callback, monitorHandler)
                    }
                    Build.VERSION.SDK_INT >= Build.VERSION_CODES.P -> {
                        cm.requestNetwork(request, callback, monitorHandler)
                    }
                    else -> {
                        cm.registerDefaultNetworkCallback(callback, monitorHandler)
                    }
                }
            } catch (t: Throwable) {
                Log.w(TAG, "register network callback", t)
            }
        }
        val active = cm.activeNetwork
        if (active != null) {
            val caps = cm.getNetworkCapabilities(active)
            if (caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) != true) {
                synchronized(monitorLock) { monitorNetwork = active }
                updateDefaultNetwork(active)
                return
            }
        }
        val underlying = cm.allNetworks.firstOrNull { net ->
            val caps = cm.getNetworkCapabilities(net)
            caps != null &&
                !caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) &&
                caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        }
        if (underlying != null) {
            synchronized(monitorLock) { monitorNetwork = underlying }
            updateDefaultNetwork(underlying)
        } else {
            listener?.updateDefaultInterface("", -1, false, false)
        }
    }

    private fun updateDefaultNetwork(network: Network) {
        val cm = getSystemService(ConnectivityManager::class.java)
        val caps = cm.getNetworkCapabilities(network)
        if (caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true) return
        val link = cm.getLinkProperties(network)
        val name = link?.interfaceName ?: ""
        if (name.isEmpty() || name == "tun0") return
        val index = runCatching { JavaNetworkInterface.getByName(name)?.index ?: -1 }.getOrDefault(-1)
        if (index == -1) return
        val expensive = caps?.let {
            !it.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
        } ?: false
        val constrained = caps?.let {
            !it.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_RESTRICTED)
        } ?: false
        val listener = synchronized(monitorLock) { monitorListener }
        listener?.updateDefaultInterface(name, index, expensive, constrained)
    }

    override fun closeDefaultInterfaceMonitor(listener: InterfaceUpdateListener?) {
        val cm = getSystemService(ConnectivityManager::class.java)
        synchronized(monitorLock) {
            if (listener == null || monitorListener === listener) {
                monitorCallback?.let {
                    runCatching { cm.unregisterNetworkCallback(it) }
                }
                monitorCallback = null
                monitorListener = null
            }
        }
    }

    override fun getInterfaces(): NetworkInterfaceIterator {
        val cm = getSystemService(ConnectivityManager::class.java)
        val dnsByInterface = HashMap<String, MutableList<String>>()
        val capsByInterface = HashMap<String, NetworkCapabilities>()
        for (network in cm.allNetworks) {
            val link = cm.getLinkProperties(network) ?: continue
            val name = link.interfaceName ?: continue
            val dns = dnsByInterface.getOrPut(name) { ArrayList() }
            for (addr in link.dnsServers) {
                addr.hostAddress?.let { dns.add(it) }
            }
            cm.getNetworkCapabilities(network)?.let { capsByInterface[name] = it }
        }
        val list = ArrayList<LibboxNetworkInterface>()
        val javaInterfaces = runCatching { JavaNetworkInterface.getNetworkInterfaces()?.toList().orEmpty() }
            .getOrDefault(emptyList())
        for (ni in javaInterfaces) {
            if (!ni.isUp) continue
            val addresses = ni.interfaceAddresses.mapNotNull { ia ->
                val addr = ia.address ?: return@mapNotNull null
                val host = if (addr is java.net.Inet6Address) {
                    runCatching { java.net.Inet6Address.getByAddress(addr.address).hostAddress }.getOrNull() ?: return@mapNotNull null
                } else {
                    addr.hostAddress ?: return@mapNotNull null
                }
                "$host/${ia.networkPrefixLength}"
            }
            val caps = capsByInterface[ni.name]
            val flags = (if (ni.isUp) 0x1 else 0) or 0x40 or
                (if (ni.isLoopback) 0x8 else 0) or
                (if (ni.isPointToPoint) 0x10 else 0) or
                (if (runCatching { ni.supportsMulticast() }.getOrDefault(false)) 0x1000 else 0)
            val item = LibboxNetworkInterface().apply {
                index = ni.index
                mtu = runCatching { ni.mtu }.getOrDefault(1500)
                name = ni.name
                this.addresses = addresses.toIterator()
                this.flags = flags
                type = Libbox.InterfaceTypeOther
                dnsServer = dnsByInterface[ni.name].orEmpty().toIterator()
                gateway = emptyList<String>().toIterator()
                metered = caps?.let { !it.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) } ?: false
            }
            list.add(item)
        }
        var pos = 0
        return object : NetworkInterfaceIterator {
            override fun hasNext(): Boolean = pos < list.size
            override fun next(): LibboxNetworkInterface = list[pos++]
        }
    }

    override fun underNetworkExtension(): Boolean = false
    override fun underAppStore(): Boolean = false
    override fun includeAllNetworks(): Boolean = false
    override fun clearDNSCache() {}

    override fun readWIFIState(): WIFIState = WIFIState("", "")

    override fun localDNSTransport(): LocalDNSTransport? = null

    override fun startNeighborMonitor(listener: NeighborUpdateListener?) {}
    override fun closeNeighborMonitor(listener: NeighborUpdateListener?) {}

    override fun registerMyInterface(name: String) {}

    override fun usePlatformShell(): Boolean = false
    override fun checkPlatformShell() {}
    override fun openShellSession(
        user: PlatformUser?,
        command: String?,
        environ: StringIterator?,
        term: String?,
        rows: Int,
        cols: Int,
    ): ShellSession? = throw UnsupportedOperationException("shell unsupported")

    override fun lookupUser(username: String?): PlatformUser? = null
    override fun lookupSFTPServer(): String = throw UnsupportedOperationException("sftp unsupported")
    override fun readSystemSSHHostKey(): String = throw UnsupportedOperationException("ssh unsupported")
    override fun tailscaleHostname(): String = ""

    override fun usePlatformBridge(): Boolean = false
    override fun createBridge(options: BridgeOptions?): BridgeSession? =
        throw UnsupportedOperationException("bridge unsupported")

    override fun sendNotification(notification: io.nekohasekai.libbox.Notification?) {}
    override fun cancelNotification(identifier: String?, typeID: Int) {}
}
