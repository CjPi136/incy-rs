package org.incy.rs

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Switch
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

class MainActivity : Activity() {
    companion object {
        private const val BG = 0xFF07090B.toInt()
        private const val CARD = 0xFF0F1317.toInt()
        private const val CARD_ACTIVE = 0xFF111B0B.toInt()
        private const val LIME = 0xFFC6FF3D.toInt()
        private const val LIME_DIM = 0xFF86B02A.toInt()
        private const val TEXT = 0xFFF2F5F7.toInt()
        private const val MUTED = 0xFF7E8892.toInt()
        private const val BORDER = 0xFF1B2127.toInt()
        private const val RED = 0xFFFF5A5A.toInt()
        private const val ORANGE = 0xFFFFB020.toInt()
        private const val REQ_VPN = 7001
        private const val REQ_NOTIF = 7002
    }

    private val main = Handler(Looper.getMainLooper())
    private val ops = Executors.newSingleThreadExecutor()
    private val pingPool = Executors.newFixedThreadPool(8)

    private var snapshot: JSONObject? = null
    private val pings = ConcurrentHashMap<String, Int>()
    private val pingAt = ConcurrentHashMap<String, Long>()
    private val rowPings = HashMap<String, TextView>()
    private var rowRefs = ArrayList<Pair<String, LinearLayout>>()
    private var selectedRowId: String? = null

    private var lastClipboard: String? = null
    private var clipboardBaseline = false
    private var busy = false
    private var busyStart = false
    private var pendingConfig: String? = null
    private var localError: String? = null
    private var localNotice: String? = null
    private var lastShownVpnError: String? = null
    private var initialized = false
    private var pendingShareText: String? = null

    private lateinit var statusPill: TextView
    private lateinit var powerView: PowerButton
    private lateinit var statusTitle: TextView
    private lateinit var serverName: TextView
    private lateinit var timerView: TextView
    private lateinit var connectButton: TextView
    private lateinit var messageView: TextView
    private lateinit var serversHeader: TextView
    private lateinit var serversContainer: LinearLayout
    private lateinit var subsHeader: TextView
    private lateinit var subsContainer: LinearLayout
    private lateinit var emptyView: TextView
    private lateinit var importInput: EditText
    private lateinit var autoClipSwitch: Switch
    private lateinit var autoConnectSwitch: Switch
    private lateinit var bypassSwitch: Switch

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            runCatching { requestPermissions(arrayOf(android.Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIF) }
        }
        buildUi()
        loadInitial()
        handleShareIntent(intent)
        main.post(tick)
    }

    override fun onNewIntent(newIntent: Intent) {
        super.onNewIntent(newIntent)
        setIntent(newIntent)
        handleShareIntent(newIntent)
    }

    private fun handleShareIntent(intent: Intent?) {
        if (intent?.action != Intent.ACTION_SEND) return
        val text = intent.getStringExtra(Intent.EXTRA_TEXT)?.trim().orEmpty()
        if (text.isEmpty()) return
        if (!initialized) {
            pendingShareText = text
            return
        }
        importInput.setText(text)
        runOp({ JSONObject(Native.importText(text)) })
    }

    override fun onDestroy() {
        main.removeCallbacks(tick)
        pingPool.shutdownNow()
        ops.shutdown()
        super.onDestroy()
    }

    private fun dp(v: Int): Int = (v * resources.displayMetrics.density).toInt()

    private fun rounded(fill: Int, radius: Int, stroke: Int? = null, strokeWidth: Int = 1): GradientDrawable {
        return GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(radius).toFloat()
            setColor(fill)
            if (stroke != null) setStroke(dp(strokeWidth), stroke)
        }
    }

    private fun textView(text: String, size: Float, color: Int, bold: Boolean = false): TextView {
        return TextView(this).apply {
            this.text = text
            textSize = size
            setTextColor(color)
            if (bold) setTypeface(Typeface.create("sans-serif-medium", Typeface.BOLD))
            includeFontPadding = false
        }
    }

    private fun actionButton(label: String, fill: Int, fg: Int, onClick: () -> Unit): TextView {
        return textView(label, 13f, fg, true).apply {
            gravity = Gravity.CENTER
            setPadding(dp(16), dp(11), dp(16), dp(11))
            background = rounded(fill, 13)
            isClickable = true
            isFocusable = true
            setOnClickListener { onClick() }
        }
    }

    private fun sectionTitle(text: String): TextView {
        return textView(text, 11f, LIME, true).apply {
            letterSpacing = 0.12f
            setPadding(dp(2), dp(18), dp(2), dp(8))
        }
    }

    private fun card(): LinearLayout {
        return LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = rounded(CARD, 18, BORDER, 1)
            setPadding(dp(16), dp(16), dp(16), dp(16))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(10) }
        }
    }

    private fun buildUi() {
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(BG)
            fitsSystemWindows = true
        }

        val header = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(20), dp(18), dp(20), dp(8))
        }
        val logo = textView("INCY", 25f, LIME, true).apply { letterSpacing = -0.02f }
        val logoRs = textView("RS", 25f, TEXT, true).apply { letterSpacing = -0.02f }
        header.addView(logo)
        header.addView(logoRs)
        header.addView(View(this), LinearLayout.LayoutParams(0, 1, 1f))
        statusPill = textView("OFFLINE", 10f, MUTED, true).apply {
            letterSpacing = 0.12f
            gravity = Gravity.CENTER
            setPadding(dp(10), dp(5), dp(10), dp(5))
            background = rounded(0xFF12171C.toInt(), 20, BORDER, 1)
        }
        header.addView(statusPill)
        root.addView(header)

        val scroll = ScrollView(this).apply {
            isVerticalScrollBarEnabled = false
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT,
            )
        }
        val content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(6), dp(16), dp(28))
        }
        scroll.addView(content)
        root.addView(scroll)

        val hero = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            background = rounded(0xFF0D1115.toInt(), 24, BORDER, 1)
            setPadding(dp(20), dp(22), dp(20), dp(20))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(12) }
        }
        powerView = PowerButton(this).apply {
            isClickable = true
            setOnClickListener { toggleVpn() }
        }
        hero.addView(powerView)
        statusTitle = textView("Отключено", 19f, TEXT, true).apply {
            setPadding(0, dp(14), 0, 0)
        }
        hero.addView(statusTitle)
        serverName = textView("Сервер не выбран", 13f, MUTED).apply {
            setPadding(0, dp(6), 0, 0)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            gravity = Gravity.CENTER
        }
        hero.addView(serverName)
        timerView = textView("00:00:00", 16f, MUTED, true).apply {
            setPadding(0, dp(12), 0, 0)
            letterSpacing = 0.08f
        }
        hero.addView(timerView)
        connectButton = actionButton("ПОДКЛЮЧИТЬ", LIME, 0xFF0A0D07.toInt()) { toggleVpn() }.apply {
            setPadding(dp(34), dp(12), dp(34), dp(12))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(16) }
        }
        hero.addView(connectButton)
        content.addView(hero)

        messageView = textView("", 12f, MUTED).apply {
            setPadding(dp(4), dp(2), dp(4), dp(6))
            visibility = View.GONE
        }
        content.addView(messageView)

        val tools = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(4) }
        }
        val pasteButton = actionButton("ИЗ БУФЕРА", 0xFF12171C.toInt(), LIME) { importFromClipboard() }
        val refreshButton = actionButton("ОБНОВИТЬ ПОДПИСКИ", 0xFF12171C.toInt(), TEXT) {
            runOp({ JSONObject(Native.refreshAll()) })
        }
        tools.addView(pasteButton, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
            rightMargin = dp(8)
        })
        tools.addView(refreshButton, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        content.addView(tools)

        serversHeader = sectionTitle("СЕРВЕРЫ")
        content.addView(serversHeader)
        serversContainer = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        content.addView(serversContainer)
        emptyView = textView(
            "Скопируйте ссылку vless://, vmess://, trojan:// или ссылку подписки — приложение подхватит её из буфера.",
            13f,
            MUTED,
        ).apply {
            setLineSpacing(0f, 1.25f)
            setPadding(dp(2), dp(4), dp(2), dp(8))
            visibility = View.GONE
        }
        content.addView(emptyView)

        subsHeader = sectionTitle("ПОДПИСКИ")
        content.addView(subsHeader)
        subsContainer = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        content.addView(subsContainer)

        content.addView(sectionTitle("НАСТРОЙКИ"))
        val settingsCard = card()
        autoClipSwitch = makeSwitch("Автоимпорт из буфера", "auto_clipboard")
        autoConnectSwitch = makeSwitch("Автоподключение", "auto_connect")
        bypassSwitch = makeSwitch("Обход РФ (bypass_ru)", "bypass_ru")
        settingsCard.addView(autoClipSwitch)
        settingsCard.addView(divider())
        settingsCard.addView(autoConnectSwitch)
        settingsCard.addView(divider())
        settingsCard.addView(bypassSwitch)
        content.addView(settingsCard)

        content.addView(sectionTitle("ИМПОРТ ВРУЧНУЮ"))
        val importCard = card()
        importInput = EditText(this).apply {
            hint = "vless://, vmess://, trojan://, https://…"
            setHintTextColor(0xFF5B6570.toInt())
            setTextColor(TEXT)
            textSize = 13f
            isSingleLine = true
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            background = rounded(0xFF0A0E11.toInt(), 13, BORDER, 1)
            setPadding(dp(12), dp(11), dp(12), dp(11))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        }
        importCard.addView(importInput)
        val importRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(10) }
        }
        val pasteIntoField = actionButton("ВСТАВИТЬ", 0xFF12171C.toInt(), TEXT) {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val text = cm.primaryClip?.takeIf { it.itemCount > 0 }
                ?.getItemAt(0)?.coerceToText(this)?.toString() ?: ""
            if (text.isNotBlank()) importInput.setText(text.trim())
        }
        val addButton = actionButton("ДОБАВИТЬ", LIME, 0xFF0A0D07.toInt()) {
            val text = importInput.text?.toString()?.trim().orEmpty()
            if (text.isEmpty()) {
                showLocalError("Введите ссылку или подписку")
            } else {
                runOp({ JSONObject(Native.importText(text)) }, onOk = { importInput.setText("") })
            }
        }
        importRow.addView(pasteIntoField, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
            rightMargin = dp(8)
        })
        importRow.addView(addButton, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        importCard.addView(importRow)
        content.addView(importCard)

        val version = textView("INCY RS · " + runCatching { Native.coreVersion() }.getOrDefault("sing-box"), 11f, 0xFF4E5862.toInt()).apply {
            gravity = Gravity.CENTER
            setPadding(0, dp(14), 0, 0)
        }
        content.addView(version)

        setContentView(root)
    }

    private fun divider(): View {
        return View(this).apply {
            setBackgroundColor(BORDER)
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(1)).apply {
                topMargin = dp(12)
                bottomMargin = dp(12)
            }
        }
    }

    private fun makeSwitch(label: String, key: String): Switch {
        return Switch(this).apply {
            text = label
            textSize = 14f
            setTextColor(TEXT)
            setPadding(dp(2), dp(3), dp(2), dp(3))
            thumbTintList = ColorStateList(
                arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
                intArrayOf(LIME, 0xFF4B555F.toInt()),
            )
            trackTintList = ColorStateList(
                arrayOf(intArrayOf(android.R.attr.state_checked), intArrayOf()),
                intArrayOf(0xFF35471A.toInt(), 0xFF1A2026.toInt()),
            )
            val listener = android.widget.CompoundButton.OnCheckedChangeListener { _, checked ->
                runOp({ JSONObject(Native.setBoolSetting(key, checked)) }, onOk = {
                    if (key == "bypass_ru" && (VpnState.running || VpnState.pending)) {
                        startVpn(force = true)
                    }
                })
            }
            tag = listener
            setOnCheckedChangeListener(listener)
        }
    }

    private fun loadInitial() {
        ops.execute {
            val init = try {
                JSONObject(Native.init(filesDir.absolutePath))
            } catch (t: Throwable) {
                JSONObject().put("ok", false).put("error", t.message ?: "Ошибка инициализации")
            }
            main.post {
                snapshot = init
                initialized = true
                render()
                schedulePings()
                val shared = pendingShareText
                pendingShareText = null
                if (!shared.isNullOrEmpty()) {
                    importInput.setText(shared)
                    runOp({ JSONObject(Native.importText(shared)) })
                }
            }
        }
    }

    private fun toggleVpn() {
        if (VpnState.running || VpnState.pending) stopVpn() else startVpn()
    }

    private fun startVpn(force: Boolean = false) {
        if (busyStart) return
        if (!force && (VpnState.running || VpnState.pending)) return
        busyStart = true
        localError = null
        VpnState.lastError = null
        lastShownVpnError = null
        ops.execute {
            val res = try {
                JSONObject(Native.buildConfig(""))
            } catch (t: Throwable) {
                JSONObject().put("ok", false).put("error", t.message ?: "Ошибка конфигурации")
            }
            main.post {
                busyStart = false
                if (!res.optBoolean("ok", false)) {
                    showLocalError(res.optString("error", "Ошибка конфигурации"))
                    return@post
                }
                val config = res.optString("config", "")
                if (config.isEmpty()) {
                    showLocalError("Пустой конфиг")
                    return@post
                }
                val prep = VpnService.prepare(this)
                if (prep != null) {
                    pendingConfig = config
                    @Suppress("DEPRECATION")
                    startActivityForResult(prep, REQ_VPN)
                } else {
                    launchVpnService(config)
                }
            }
        }
    }

    private fun launchVpnService(config: String) {
        VpnState.lastError = null
        VpnState.pending = true
        val intent = Intent(this, IncyVpnService::class.java)
            .setAction(IncyVpnService.ACTION_START)
            .putExtra(IncyVpnService.EXTRA_CONFIG, config)
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                startForegroundService(intent)
            } else {
                startService(intent)
            }
        } catch (t: Throwable) {
            VpnState.pending = false
            showLocalError(t.message ?: "Не удалось запустить VPN")
        }
    }

    private fun stopVpn() {
        VpnState.pending = false
        val intent = Intent(this, IncyVpnService::class.java).setAction(IncyVpnService.ACTION_STOP)
        runCatching { startService(intent) }.onFailure { showLocalError(it.message ?: "Ошибка остановки") }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_VPN) {
            val config = pendingConfig
            pendingConfig = null
            if (resultCode == RESULT_OK && config != null) {
                launchVpnService(config)
            } else {
                VpnState.pending = false
                showLocalError("Без разрешения Android VPN подключение невозможно")
            }
        }
    }

    private fun runOp(block: () -> JSONObject, onOk: ((JSONObject) -> Unit)? = null) {
        if (busy) return
        busy = true
        localError = null
        updateLiveState()
        ops.execute {
            val res = try {
                block()
            } catch (t: Throwable) {
                JSONObject().put("ok", false).put("error", t.message ?: "Ошибка")
            }
            main.post {
                busy = false
                handleResult(res, onOk)
                updateLiveState()
            }
        }
    }

    private fun handleResult(res: JSONObject, onOk: ((JSONObject) -> Unit)? = null) {
        val ok = res.optBoolean("ok", false)
        val err = res.optString("error", "")
        if (res.has("snapshot") && !res.isNull("snapshot")) {
            runCatching { snapshot = res.getJSONObject("snapshot") }
        }
        if (!ok) {
            localError = if (err.isNotEmpty()) err else "Ошибка"
            localNotice = null
            render()
            return
        }
        localError = null
        if (res.has("message")) {
            localNotice = res.optString("message", "")
        }
        render()
        onOk?.invoke(res)

        val action = res.optString("action", "")
        if (action.isNotEmpty() && action != "null") {
            when {
                action == "connect" -> startVpn()
                action == "disconnect" -> stopVpn()
                action == "toggle" -> toggleVpn()
                action.startsWith("status:") -> {
                    val on = action.removePrefix("status:") == "true"
                    localNotice = if (on) "VPN подключён" else "VPN отключён"
                    renderMessage()
                }
            }
            return
        }
        val selected = res.optString("selectedId", "")
        if (res.has("autoConnect") && res.optBoolean("autoConnect", false) &&
            selected.isNotEmpty() && selected != "null"
        ) {
            startVpn()
        }
    }

    private fun showLocalError(message: String) {
        localError = message
        localNotice = null
        renderMessage()
    }

    private fun renderMessage() {
        val err = localError ?: snapshot?.let { if (it.isNull("error")) null else it.optString("error", "").takeIf { s -> s.isNotEmpty() } }
        val notice = localNotice ?: snapshot?.let { if (it.isNull("notice")) null else it.optString("notice", "").takeIf { s -> s.isNotEmpty() } }
        val msg = err ?: notice
        if (msg.isNullOrEmpty()) {
            messageView.visibility = View.GONE
        } else {
            messageView.visibility = View.VISIBLE
            messageView.text = msg
            messageView.setTextColor(if (err != null) RED else LIME_DIM)
        }
    }

    private fun render() {
        val snap = snapshot ?: return
        val settings = snap.optJSONObject("settings")
        if (settings != null) {
            setSwitchSilently(autoClipSwitch, settings.optBoolean("auto_clipboard", true))
            setSwitchSilently(autoConnectSwitch, settings.optBoolean("auto_connect", true))
            setSwitchSilently(bypassSwitch, settings.optBoolean("bypass_ru", true))
        }

        val selectedId = if (snap.isNull("selectedId")) null else snap.optString("selectedId", null)
        val servers = snap.optJSONArray("servers") ?: JSONArray()
        val subs = snap.optJSONArray("subscriptions") ?: JSONArray()

        serversHeader.text = "СЕРВЕРЫ · ${servers.length()}"
        serversContainer.removeAllViews()
        rowPings.clear()
        rowRefs.clear()
        selectedRowId = selectedId

        var selectedName = "Сервер не выбран"
        for (i in 0 until servers.length()) {
            val s = servers.optJSONObject(i) ?: continue
            val id = s.optString("id")
            val name = s.optString("name", "Без названия")
            if (id == selectedId) selectedName = name
            if (i >= 200) continue
            val row = buildServerRow(s, id == selectedId)
            serversContainer.addView(row)
            rowRefs.add(id to row)
        }
        serverName.text = selectedName

        emptyView.visibility = if (servers.length() == 0) View.VISIBLE else View.GONE

        subsHeader.text = "ПОДПИСКИ · ${subs.length()}"
        subsContainer.removeAllViews()
        for (i in 0 until subs.length()) {
            val sub = subs.optJSONObject(i) ?: continue
            subsContainer.addView(buildSubRow(sub))
        }
        if (subs.length() == 0) {
            val none = textView("Подписок пока нет", 13f, MUTED).apply {
                setPadding(dp(2), dp(4), dp(2), dp(4))
            }
            subsContainer.addView(none)
        }
        renderMessage()
        updateLiveState()
        schedulePings()
    }

    private fun setSwitchSilently(sw: Switch, value: Boolean) {
        if (value == sw.isChecked) return
        val listener = sw.tag as? android.widget.CompoundButton.OnCheckedChangeListener
        sw.setOnCheckedChangeListener(null)
        sw.isChecked = value
        sw.setOnCheckedChangeListener(listener)
    }

    private fun buildServerRow(s: JSONObject, selected: Boolean): LinearLayout {
        val id = s.optString("id")
        val name = s.optString("name", "Без названия")
        val proto = s.optString("protocol", "")
        val detail = s.optString("detail", "")
        val manual = s.optBoolean("manual", false)

        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            background = rounded(if (selected) CARD_ACTIVE else CARD, 15, if (selected) LIME else BORDER, 1)
            setPadding(dp(12), dp(11), dp(12), dp(11))
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { bottomMargin = dp(7) }
            isClickable = true
            setOnClickListener { selectServer(id) }
            if (manual) {
                setOnLongClickListener {
                    AlertDialog.Builder(this@MainActivity)
                        .setTitle("Удалить сервер?")
                        .setMessage(name)
                        .setPositiveButton("Удалить") { _, _ ->
                            runOp({ JSONObject(Native.removeServer(id)) }, onOk = {
                                if (VpnState.running || VpnState.pending) startVpn(force = true)
                            })
                        }
                        .setNegativeButton("Отмена", null)
                        .show()
                    true
                }
            }
        }
        val badge = textView(proto, 10f, if (selected) 0xFF0A0D07.toInt() else LIME, true).apply {
            gravity = Gravity.CENTER
            setPadding(dp(7), dp(4), dp(7), dp(4))
            background = rounded(if (selected) LIME else 0xFF17220D.toInt(), 8)
            minWidth = dp(42)
        }
        row.addView(badge, LinearLayout.LayoutParams(
            ViewGroup.LayoutParams.WRAP_CONTENT,
            ViewGroup.LayoutParams.WRAP_CONTENT,
        ).apply { rightMargin = dp(11) })

        val mid = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        mid.addView(textView(name, 14f, TEXT, selected).apply {
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        })
        mid.addView(textView(detail, 11f, MUTED).apply {
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setPadding(0, dp(3), 0, 0)
        })
        row.addView(mid)

        val ping = textView(pingLabel(pings[id]), 11f, pingColor(pings[id]), true).apply {
            gravity = Gravity.END
            setPadding(dp(8), 0, 0, 0)
            minWidth = dp(54)
        }
        row.addView(ping)
        rowPings[id] = ping
        return row
    }

    private fun buildSubRow(sub: JSONObject): LinearLayout {
        val id = sub.optString("id")
        val name = sub.optString("name", "Подписка")
        val count = sub.optInt("count", 0)
        val used = sub.optLong("used", 0)
        val total = sub.optLong("total", 0)
        val updatedAt = sub.optLong("updatedAt", 0)
        val expires = if (sub.isNull("expires")) 0L else sub.optLong("expires", 0)
        val announce = if (sub.isNull("announce")) "" else sub.optString("announce", "")

        val box = card()
        val top = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        top.addView(textView(name, 15f, TEXT, true).apply {
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        })
        top.addView(textView("$count", 11f, LIME, true).apply {
            setPadding(dp(8), dp(3), dp(8), dp(3))
            background = rounded(0xFF17220D.toInt(), 8)
        })
        box.addView(top)

        val meta = StringBuilder()
        if (updatedAt > 0) meta.append("обновлено ").append(formatDate(updatedAt))
        if (total > 0) {
            if (meta.isNotEmpty()) meta.append(" · ")
            meta.append(formatBytes(used)).append(" / ").append(formatBytes(total))
        }
        if (expires > 0) {
            if (meta.isNotEmpty()) meta.append(" · ")
            meta.append("до ").append(formatDate(expires))
        }
        if (meta.isNotEmpty()) {
            box.addView(textView(meta.toString(), 11f, MUTED).apply {
                setPadding(0, dp(6), 0, 0)
            })
        }
        if (announce.isNotEmpty()) {
            box.addView(textView(announce, 12f, ORANGE).apply {
                setPadding(0, dp(6), 0, 0)
            })
        }
        val buttons = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            layoutParams = LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            ).apply { topMargin = dp(11) }
        }
        buttons.addView(actionButton("ОБНОВИТЬ", 0xFF12171C.toInt(), LIME) {
            runOp({ JSONObject(Native.refreshSubscription(id)) })
        }, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply {
            rightMargin = dp(8)
        })
        buttons.addView(actionButton("УДАЛИТЬ", 0xFF1E1414.toInt(), RED) {
            AlertDialog.Builder(this@MainActivity)
                .setTitle("Удалить подписку?")
                .setMessage(name)
                .setPositiveButton("Удалить") { _, _ ->
                    runOp({ JSONObject(Native.removeSubscription(id)) }, onOk = {
                        if (VpnState.running || VpnState.pending) startVpn(force = true)
                    })
                }
                .setNegativeButton("Отмена", null)
                .show()
        }, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        box.addView(buttons)
        return box
    }

    private fun selectServer(id: String) {
        runOp({ JSONObject(Native.selectServer(id)) }, onOk = {
            if (VpnState.running || VpnState.pending) startVpn(force = true)
        })
    }

    private fun schedulePings() {
        val snap = snapshot ?: return
        val servers = snap.optJSONArray("servers") ?: return
        val now = System.currentTimeMillis()
        for (i in 0 until minOf(servers.length(), 200)) {
            val s = servers.optJSONObject(i) ?: continue
            val id = s.optString("id")
            val host = s.optString("host")
            val port = s.optInt("port", 0)
            if (host.isEmpty() || port <= 0) continue
            val last = pingAt[id] ?: 0L
            if (now - last < 30_000L) continue
            pingAt[id] = now
            val rawProto = s.optString("protocolRaw", s.optString("protocol", "")).lowercase()
            if (rawProto.startsWith("hysteria")) {
                pings[id] = -2
                main.post {
                    rowPings[id]?.let { tv ->
                        tv.text = pingLabel(-2)
                        tv.setTextColor(pingColor(-2))
                    }
                }
                continue
            }
            pings[id] = 0
            pingPool.execute {
                val ms = pingHost(host, port)
                pings[id] = ms
                main.post {
                    rowPings[id]?.let { tv ->
                        tv.text = pingLabel(ms)
                        tv.setTextColor(pingColor(ms))
                    }
                }
            }
        }
    }

    private fun pingHost(host: String, port: Int): Int {
        val start = System.nanoTime()
        return try {
            val cm = getSystemService(ConnectivityManager::class.java)
            val network = cm?.allNetworks?.firstOrNull { net ->
                val caps = cm.getNetworkCapabilities(net) ?: return@firstOrNull false
                !caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) &&
                    caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            }
            val resolved = runCatching {
                if (network != null) network.getAllByName(host) else InetAddress.getAllByName(host)
            }.getOrDefault(emptyArray())
            val addr = resolved.firstOrNull { it is Inet4Address } ?: resolved.firstOrNull()
            Socket().use { socket ->
                if (network != null) runCatching { network.bindSocket(socket) }
                IncyVpnService.protectSocket(socket)
                if (addr != null) {
                    socket.connect(InetSocketAddress(addr, port), 2500)
                } else {
                    socket.connect(InetSocketAddress(host, port), 2500)
                }
            }
            val ms = ((System.nanoTime() - start) / 1_000_000L).toInt()
            if (ms < 1) 1 else ms
        } catch (_: Throwable) {
            -1
        }
    }

    private fun pingLabel(ms: Int?): String = when {
        ms == null -> "—"
        ms == 0 -> "…"
        ms == -2 -> "UDP"
        ms < 0 -> "нет"
        else -> "$ms ms"
    }

    private fun pingColor(ms: Int?): Int = when {
        ms == null -> MUTED
        ms == 0 -> MUTED
        ms == -2 -> LIME_DIM
        ms < 0 -> RED
        ms < 150 -> LIME_DIM
        ms < 400 -> ORANGE
        else -> RED
    }

    private fun importFromClipboard() {
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val text = cm.primaryClip?.takeIf { it.itemCount > 0 }
            ?.getItemAt(0)?.coerceToText(this)?.toString()?.trim().orEmpty()
        if (text.isEmpty()) {
            showLocalError("Буфер обмена пуст")
            return
        }
        importInput.setText(text)
        runOp({ JSONObject(Native.importText(text)) })
    }

    private fun checkClipboard() {
        val snap = snapshot ?: return
        val settings = snap.optJSONObject("settings") ?: return
        if (!settings.optBoolean("auto_clipboard", true)) return
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val text = cm.primaryClip?.takeIf { it.itemCount > 0 }
            ?.getItemAt(0)?.coerceToText(this)?.toString()?.trim().orEmpty()
        if (text.isEmpty()) return
        if (!clipboardBaseline) {
            clipboardBaseline = true
            lastClipboard = text
            return
        }
        if (text == lastClipboard) return
        if (!Native.shouldAutoImport(text)) {
            lastClipboard = text
            return
        }
        if (busy || busyStart) return
        lastClipboard = text
        runOp({ JSONObject(Native.importText(text)) })
    }

    private fun updateLiveState() {
        val running = VpnState.running
        val pending = VpnState.pending || busyStart
        val active = running || pending
        powerView.active = active && running
        if (VpnState.lastError != null && VpnState.lastError != lastShownVpnError) {
            lastShownVpnError = VpnState.lastError
            localError = VpnState.lastError
            renderMessage()
        }
        when {
            running -> {
                statusTitle.text = "Подключено"
                statusTitle.setTextColor(TEXT)
                statusPill.text = "ONLINE"
                statusPill.setTextColor(LIME)
                statusPill.background = rounded(0xFF17220D.toInt(), 20, LIME_DIM, 1)
                connectButton.text = "ОТКЛЮЧИТЬ"
                connectButton.background = rounded(0xFF1E1414.toInt(), 13, RED, 1)
                connectButton.setTextColor(RED)
                connectButton.isEnabled = true
            }
            pending -> {
                statusTitle.text = "Подключение…"
                statusTitle.setTextColor(LIME)
                statusPill.text = if (busy) "SYNC" else "CONNECT"
                statusPill.setTextColor(LIME)
                statusPill.background = rounded(0xFF17220D.toInt(), 20, LIME_DIM, 1)
                connectButton.text = "ПОДОЖДИТЕ"
                connectButton.background = rounded(0xFF12171C.toInt(), 13, BORDER, 1)
                connectButton.setTextColor(MUTED)
                connectButton.isEnabled = false
            }
            else -> {
                statusTitle.text = "Отключено"
                statusTitle.setTextColor(TEXT)
                statusPill.text = if (busy) "SYNC" else "OFFLINE"
                statusPill.setTextColor(MUTED)
                statusPill.background = rounded(0xFF12171C.toInt(), 20, BORDER, 1)
                connectButton.text = "ПОДКЛЮЧИТЬ"
                connectButton.background = rounded(LIME, 13)
                connectButton.setTextColor(0xFF0A0D07.toInt())
                connectButton.isEnabled = !pending
            }
        }
        powerView.active = running
        if (running && VpnState.startedAt > 0) {
            val secs = ((System.currentTimeMillis() - VpnState.startedAt) / 1000L).coerceAtLeast(0)
            val h = secs / 3600
            val m = (secs % 3600) / 60
            val s = secs % 60
            timerView.text = String.format(Locale.US, "%02d:%02d:%02d", h, m, s)
            timerView.setTextColor(LIME)
        } else if (pending) {
            timerView.text = "--:--:--"
            timerView.setTextColor(LIME_DIM)
        } else {
            timerView.text = "00:00:00"
            timerView.setTextColor(MUTED)
        }
    }

    private val tick = object : Runnable {
        override fun run() {
            updateLiveState()
            checkClipboard()
            for ((id, tv) in rowPings) {
                val ms = pings[id]
                tv.text = pingLabel(ms)
                tv.setTextColor(pingColor(ms))
            }
            if (System.currentTimeMillis() / 1000 % 10 == 0L) schedulePings()
            main.postDelayed(this, 500)
        }
    }

    private fun formatBytes(bytes: Long): String {
        if (bytes <= 0) return "0 Б"
        val units = arrayOf("Б", "КБ", "МБ", "ГБ", "ТБ")
        var value = bytes.toDouble()
        var idx = 0
        while (value >= 1024 && idx < units.size - 1) {
            value /= 1024
            idx++
        }
        return if (idx == 0) "${value.toLong()} ${units[idx]}" else String.format(Locale.US, "%.1f %s", value, units[idx])
    }

    private fun formatDate(unix: Long): String {
        return SimpleDateFormat("dd.MM.yy HH:mm", Locale.getDefault()).format(Date(unix * 1000))
    }
}

class PowerButton(context: Context) : View(context) {
    var active = false
        set(value) {
            if (field != value) {
                field = value
                invalidate()
            }
        }

    private val fill = Paint(Paint.ANTI_ALIAS_FLAG)
    private val stroke = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
    }
    private val rect = RectF()

    private fun dp(v: Int): Float = v * resources.displayMetrics.density

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val size = dp(112).toInt()
        setMeasuredDimension(size, size)
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val cx = width / 2f
        val cy = height / 2f
        val radius = minOf(width, height) / 2f - dp(2)
        fill.color = if (active) 0xFF16220B.toInt() else 0xFF11161B.toInt()
        canvas.drawCircle(cx, cy, radius, fill)
        val color = if (active) 0xFFC6FF3D.toInt() else 0xFF39434D.toInt()
        stroke.color = color
        stroke.strokeWidth = dp(3)
        val inset = dp(27)
        rect.set(inset, inset, width - inset, height - inset)
        canvas.drawArc(rect, -60f, 300f, false, stroke)
        stroke.strokeWidth = dp(4).toFloat()
        canvas.drawLine(cx, dp(19), cx, cy - dp(4), stroke)
    }
}
