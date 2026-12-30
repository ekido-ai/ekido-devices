package xyz.ekido.app

import android.content.Context
import java.io.IOException
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit

/** An answer from this phone, and how long it took. */
data class Said(val text: String, val milliseconds: Long)

/**
 * Lets the owner ask the model that is already on the phone for its work. Nothing leaves the phone, so it answers without internet too.
 * The model there isn't trained for the task: that is what a customer pays for, and the screen says so.
 */
object Ask {
    /** The engine takes one user at a time: the work, or the owner. */
    val engine = Semaphore(1)
    private var model = 0L
    private var file: String? = null
    private var used = 0L

    fun ready(context: Context): Boolean = Models(context).any() != null

    /** Blocks for a few seconds. Null when the phone is busy with paid work. */
    @Synchronized
    fun ask(context: Context, prompt: String, words: Int): Said? {
        val path = Models(context).any()?.path ?: throw IOException("no model on this phone")
        if (model == 0L) {
            if (!engine.tryAcquire(200, TimeUnit.MILLISECONDS)) return null
            Engine.stop(false)
            model = Engine.load(path, null, tune = false)
            if (model == 0L) { engine.release(); throw IOException("the model could not be loaded") }
            file = path
            Thread({ while (!closeIfIdle()) Thread.sleep(2_000) }, "ekido-ask-end").start()
        }
        val start = System.nanoTime()
        val answer = Engine.run(model, arrayOf(prompt.toByteArray()), words, IntArray(1)) ?: throw IOException("the engine stopped")
        used = System.nanoTime()
        return Said(String(answer[0]).trim(), (used - start) / 1_000_000)
    }

    /** Gives the engine back half a minute after the last question, or as soon as paid work waits for it. */
    @Synchronized
    private fun closeIfIdle(): Boolean {
        if (model == 0L) return true
        val idle = (System.nanoTime() - used) / 1_000_000
        if (idle < (if (engine.hasQueuedThreads()) 3_000 else 30_000)) return false
        Engine.free(model)
        model = 0L
        engine.release()
        return true
    }
}
