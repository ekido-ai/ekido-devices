package xyz.ekido.app

import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.BatteryManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import java.io.File
import java.io.IOException

enum class Step { STARTING, PAUSED, NO_CHARGER, NO_WIFI, WARM, LOOKING, DOWNLOADING, WORKING, OFFLINE, BLOCKED, TOO_OLD }

data class Now(val step: Step, val label: String = "", val percent: Int = 0)

/** What the screen shows. Changed by the work thread, read on the main thread. */
object Live {
    @Volatile var now = Now(Step.STARTING)
        private set
    @Volatile var me: Me? = null
        private set
    @Volatile var listener: (() -> Unit)? = null
    private val main = Handler(Looper.getMainLooper())
    private var model = 0L

    /** The model the work is done with, or 0. It is set back to 0 before the model is freed. */
    @Synchronized fun using(model: Long) { this.model = model }
    @Synchronized fun written(): Int = if (model == 0L) 0 else Engine.written(model)


    fun set(now: Now) { this.now = now; tell() }
    fun set(me: Me) { this.me = me; tell() }
    private fun tell() { main.post { listener?.invoke() } }
}

/** Asks for pieces of work and does them, but only while the phone is on its charger, on Wi-Fi and cool. */
class WorkService : Service() {
    private lateinit var store: Store
    private lateinit var api: Api
    private lateinit var models: Models
    private lateinit var wake: PowerManager.WakeLock
    private val lock = Object()
    @Volatile private var running = true
    @Volatile private var condition = Condition(false, false, 0, 0)
    private var warm = false
    private var holds = false  // the engine is with the work, not with [Ask]
    private var shown = 0L

    private val battery = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = measure(intent)
    }
    private val network = object : ConnectivityManager.NetworkCallback() {
        override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) =
            changed(condition.copy(unmetered = capabilities.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)))
        override fun onLost(network: Network) = changed(condition.copy(unmetered = false))
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        store = Store(this)
        api = Api(store)
        models = Models(this)
        wake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "ekido:work").apply { setReferenceCounted(false) }
        getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel(CHANNEL, getString(R.string.channel), NotificationManager.IMPORTANCE_LOW))
        if (Build.VERSION.SDK_INT >= 34) startForeground(1, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE) else startForeground(1, notification())
        registerReceiver(battery, IntentFilter(Intent.ACTION_BATTERY_CHANGED))?.let(::measure)
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network)
        Thread({ work() }, "ekido-work").start()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            PAUSE -> store.paused = true
            RESUME -> store.paused = false
        }
        changed(condition)
        return START_STICKY
    }

    override fun onDestroy() {
        running = false
        changed(condition)
        unregisterReceiver(battery)
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network)
        super.onDestroy()
    }

    private fun measure(intent: Intent) = changed(condition.copy(
        charging = intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0,
        percent = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, 0) * 100 / intent.getIntExtra(BatteryManager.EXTRA_SCALE, 100).coerceAtLeast(1),
        temperature = intent.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0),
    ))

    /** Called on the main thread or a network thread. Stops the engine at once when work is no longer allowed. */
    private fun changed(new: Condition) = synchronized(lock) {
        condition = new
        warm = new.temperature >= if (warm) COOL_AGAIN else TOO_WARM
        if (holds) Engine.stop(blocker() != null)  // the owner's own question isn't work, so it isn't stopped
        lock.notifyAll()
    }

    private fun blocker(): Step? = when {
        !running || store.paused -> Step.PAUSED
        !condition.charging -> Step.NO_CHARGER
        !condition.unmetered -> Step.NO_WIFI
        warm -> Step.WARM
        else -> null
    }

    private fun pause(milliseconds: Long) = synchronized(lock) { if (running) lock.wait(milliseconds) }

    private fun show(now: Now) {
        if (now == Live.now) return
        // Android drops the updates of an app that sends too many, and a fast download would.
        val time = System.nanoTime()
        if (now.step == Step.DOWNLOADING && Live.now.step == Step.DOWNLOADING && time - shown < 1_000_000_000) return
        shown = time
        Live.set(now)
        getSystemService(NotificationManager::class.java).notify(1, notification())
    }

    private fun work() {
        if (!Engine.supported()) return show(Now(Step.TOO_OLD))
        var loaded: Loaded? = null
        var ahead: Piece? = null  // asked for together with others, but it is another kind of work: it comes next
        var idle = FIRST_WAIT
        fun unload() {
            Live.using(0)
            loaded?.let { Engine.free(it.model) }
            loaded = null
            if (holds) { synchronized(lock) { holds = false }; Ask.engine.release() }
        }
        try {
            while (running) {
                val blocker = blocker()
                if (blocker != null) {
                    unload()
                    ahead?.let { giveBack(it) }
                    ahead = null
                    if (wake.isHeld) wake.release()
                    show(Now(blocker))
                    pause(10 * 60_000)
                    idle = FIRST_WAIT
                    continue
                }
                wake.acquire(15 * 60_000)
                try {
                    if (Live.me == null) Live.set(api.me())
                    val piece = ahead ?: api.lease(condition, models.have())
                    ahead = null
                    if (piece == null) {
                        show(Now(Step.LOOKING))
                        if (idle >= LONGEST_WAIT) unload()
                        wake.release()
                        pause(idle)
                        idle = (idle * 2).coerceAtMost(LONGEST_WAIT)
                        continue
                    }
                    idle = FIRST_WAIT
                    val end = System.currentTimeMillis() + piece.deadlineSeconds * 1000L
                    val pieces = mutableListOf(piece)
                    try {
                        val file = models.get(piece.model, { show(Now(Step.DOWNLOADING, percent = it)) }, { blocker() == null && System.currentTimeMillis() < end })
                        if (file == null) { giveBack(piece); continue }
                        if (loaded?.file != file) {
                            unload()
                            show(Now(Step.WORKING, piece.label))
                            Ask.engine.acquire()
                            synchronized(lock) { holds = true; Engine.stop(blocker() != null) }
                            loaded = open(file).also { Live.using(it.model) }
                        }
                        // Fill a batch with matching pieces. The engine splits a piece if it needs fewer rows.
                        val rows = Engine.rows(loaded!!.model)
                        while (pieces.sumOf { it.prompts.size } < rows && blocker() == null) {
                            val more = api.lease(condition, models.have(), pieces) ?: break
                            if (more.model == piece.model && more.maxTokens == piece.maxTokens) pieces += more else { ahead = more; break }
                        }
                        if (!answer(pieces, loaded!!)) {
                            if (blocker() == null && loaded!!.npu) {
                                // The NPU gave up on work the CPU can do.
                                Log.w(TAG, "the NPU failed, going on with the CPU")
                                npuFailed(file)
                                unload()
                            }
                            pieces.forEach { giveBack(it) }
                        }
                    } catch (e: IOException) {
                        pieces.forEach { giveBack(it, "error") }
                        throw e
                    }
                } catch (e: Refused) {
                    Log.w(TAG, "refused: ${e.code}")
                    if (e.code == "DEVICE_BLOCKED") return show(Now(Step.BLOCKED))
                    if (e.code != "LEASE_ENDED") { show(Now(Step.OFFLINE)); pause(60_000) }
                } catch (e: IOException) {
                    Log.w(TAG, "not reachable: ${e.javaClass.simpleName} ${e.message}")
                    show(Now(Step.OFFLINE))
                    pause(30_000)
                }
            }
        } finally {
            unload()
            if (wake.isHeld) wake.release()
        }
    }

    private class Loaded(val file: File, val model: Long, val npu: Boolean)

    /** Opens the model, on the NPU if the phone has one we know, has the room, and didn't fail with this model before. */
    private fun open(file: File): Loaded {
        val memory = ActivityManager.MemoryInfo().also { getSystemService(ActivityManager::class.java).getMemoryInfo(it) }
        val tried = File(file.path + ".npu-tried")
        val times = if (tried.exists()) tried.readText().toIntOrNull() ?: NPU_TRIES else 0
        if (memory.availMem > NPU_ROOM && times < NPU_TRIES) {
            // Written before and removed after the first answers: if the phone's library takes the app down, it isn't tried for ever.
            tried.writeText("${times + 1}")
            val model = Engine.load(file.path, file.path + ".npu", tune = true)
            if (model != 0L) {
                val npu = Engine.npu(model)
                if (!npu) npuFailed(file)
                return Loaded(file, model, npu)
            }
        }
        val model = Engine.load(file.path, null, tune = true)
        if (model == 0L) throw IOException("the model could not be loaded")
        return Loaded(file, model, false)
    }

    private fun npuFailed(file: File) = File(file.path + ".npu-tried").writeText("$NPU_TRIES")

    /** Answers all the pieces together. False when it was stopped or the engine failed. */
    private fun answer(pieces: List<Piece>, loaded: Loaded): Boolean {
        show(Now(Step.WORKING, pieces[0].label))
        val before = condition
        val prompts = pieces.flatMap { it.prompts }
        val tokens = IntArray(prompts.size)
        val start = System.nanoTime()
        val answers = Engine.run(loaded.model, Array(prompts.size) { prompts[it].toByteArray() }, pieces[0].maxTokens, tokens)?.map { String(it) } ?: return false
        val milliseconds = (System.nanoTime() - start) / 1_000_000
        if (loaded.npu) File(loaded.file.path + ".npu-tried").delete()
        record(prompts.size, tokens.sum(), milliseconds, before, loaded.npu)
        var from = 0
        for (piece in pieces) {
            val to = from + piece.prompts.size
            try {
                send(piece, answers.subList(from, to), tokens.copyOfRange(from, to), milliseconds * piece.prompts.size / prompts.size)
            } catch (e: Refused) {
                // One piece that came too late must not cost the others.
                if (e.code != "LEASE_ENDED") throw e
                Log.w(TAG, "a piece came too late")
            }
            from = to
        }
        Live.set(api.me())
        rest(milliseconds)
        return true
    }

    private fun send(piece: Piece, answers: List<String>, tokens: IntArray, milliseconds: Long) {
        // Sending the same result again is safe, and it isn't paid twice.
        for (attempt in 1..3) {
            try {
                api.finish(piece, answers, tokens, milliseconds, condition)
                break
            } catch (e: IOException) {
                if (attempt == 3) throw e
                pause(attempt * 3_000L)
            }
        }
    }

    /** A warm phone works at a slower, steady pace, so it doesn't run hot, stop and start again. */
    private fun rest(worked: Long) {
        // The outside of a phone gets hot before its battery does, and Android then slows everything down for its owner too.
        val status = if (Build.VERSION.SDK_INT >= 29) getSystemService(PowerManager::class.java).currentThermalStatus else 0
        val times = when {
            condition.temperature >= COOL_AGAIN + 10 || status >= PowerManager.THERMAL_STATUS_SEVERE -> 3
            condition.temperature >= COOL_AGAIN || status >= PowerManager.THERMAL_STATUS_MODERATE -> 1
            else -> 0
        }
        val end = System.nanoTime() + worked * times * 1_000_000
        while (blocker() == null) {
            val left = (end - System.nanoTime()) / 1_000_000
            if (left <= 0) return
            pause(left)
        }
    }

    private fun giveBack(piece: Piece, why: String? = null) {
        val reason = why ?: when (blocker()) {
            Step.PAUSED -> "paused"
            Step.NO_CHARGER -> "unplugged"
            Step.NO_WIFI -> "network"
            Step.WARM -> "warm"
            else -> "error"
        }
        // If this doesn't arrive, the piece goes to another phone when its time is up.
        runCatching { api.release(piece, reason) }.onFailure { Log.w(TAG, "release: ${it.message}") }
    }

    /** Speed, heat and battery, for us to learn what a phone can do. Kept on the phone; no row's text is in it. */
    private fun record(rows: Int, tokens: Int, milliseconds: Long, before: Condition, npu: Boolean) {
        val file = File(filesDir, "speed.csv")
        if (file.length() > 1_000_000) file.delete()
        if (!file.exists()) file.writeText("time,rows,tokens,milliseconds,battery_percent,battery_temp_dc,engine\n")
        file.appendText("${System.currentTimeMillis() / 1000},$rows,$tokens,$milliseconds,${before.percent},${before.temperature},${if (npu) "npu" else "cpu"}\n")
    }

    private fun notification(): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.mark).setColor(getColor(R.color.saffron))
            .setContentTitle(words(this, Live.now)).setContentIntent(open).setOngoing(true).setShowWhen(false).build()
    }

    companion object {
        const val PAUSE = "pause"
        const val RESUME = "resume"
        private const val TAG = "Ekido"
        private const val CHANNEL = "work"
        private const val TOO_WARM = 400  // tenths of a degree, the server's limit too
        private const val COOL_AGAIN = 380  // many phones report whole degrees, and one that charges with its screen on may never get under 37
        private const val NPU_TRIES = 2
        private const val NPU_ROOM = 2_500_000_000L  // the NPU's copy of the weights and the memory for 256 rows
        private const val FIRST_WAIT = 30_000L
        private const val LONGEST_WAIT = 2 * 60_000L  // a run starts within two minutes; a phone on its charger can afford the question

        fun start(context: Context, action: String? = null) {
            context.startForegroundService(Intent(context, WorkService::class.java).setAction(action))
        }

        fun words(context: Context, now: Now): String = when (now.step) {
            Step.STARTING -> context.getString(R.string.starting)
            Step.PAUSED -> context.getString(R.string.paused)
            Step.NO_CHARGER -> context.getString(R.string.no_charger)
            Step.NO_WIFI -> context.getString(R.string.no_wifi)
            Step.WARM -> context.getString(R.string.warm)
            Step.LOOKING -> context.getString(R.string.looking)
            Step.DOWNLOADING -> context.getString(R.string.downloading, now.percent)
            Step.WORKING -> if (now.label == "Writing product descriptions") context.getString(R.string.work_descriptions) else now.label
            Step.OFFLINE -> context.getString(R.string.offline)
            Step.BLOCKED -> context.getString(R.string.blocked)
            Step.TOO_OLD -> context.getString(R.string.too_old)
        }
    }
}

/** After a restart of the phone or an update of the app, it goes on by itself. */
class Restart : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action in listOf(Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED) && Store(context).deviceId != null) WorkService.start(context)
    }
}
