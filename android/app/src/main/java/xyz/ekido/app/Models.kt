package xyz.ekido.app

import android.content.Context
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/** Model files, each named after its SHA-256. A file gets that name only after it was checked, so a name that is there can be trusted. */
class Models(context: Context) {
    private val folder = File(context.noBackupFilesDir, "models").apply { mkdirs() }

    fun have(): List<String> = folder.listFiles().orEmpty().filter { it.name.endsWith(".gguf") }.map { it.name.removeSuffix(".gguf") }

    /** The model that is on the phone, if there is one. */
    fun any(): File? = folder.listFiles().orEmpty().firstOrNull { it.name.endsWith(".gguf") }

    /** The checked file, downloaded first if needed. A stopped download goes on where it was. [keepGoing] is asked while it runs. */
    fun get(model: Model, progress: (Int) -> Unit, keepGoing: () -> Boolean): File? {
        if (!model.sha256.matches(Regex("[0-9a-f]{64}"))) throw IOException("bad model name")
        val file = File(folder, "${model.sha256}.gguf")
        if (file.exists()) return file
        // Only one model at a time: phones have little room.
        folder.listFiles().orEmpty().filter { !it.name.startsWith(model.sha256) }.forEach { it.delete() }
        if (folder.usableSpace < model.bytes + SPARE) throw IOException("not enough space")
        val part = File(folder, "${model.sha256}.part")
        if (part.length() > model.bytes) part.delete()
        if (part.length() < model.bytes && !download(model, part, progress, keepGoing)) return null
        if (!Core.fileMatches(part.path, model.sha256, model.bytes)) {
            part.delete()
            throw IOException("the model file is not the one the server named")
        }
        if (!part.renameTo(file)) throw IOException("could not save the model")
        return file
    }

    private fun download(model: Model, part: File, progress: (Int) -> Unit, keepGoing: () -> Boolean): Boolean {
        val connection = open(URL(model.url), part.length())
        try {
            val append = connection.responseCode == 206
            if (!append && connection.responseCode != 200) throw IOException("download: ${connection.responseCode}")
            var got = if (append) part.length() else 0L
            connection.inputStream.use { input ->
                FileOutputStream(part, append).use { out ->
                    val buffer = ByteArray(64 * 1024)
                    var shown = -1
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        got += n
                        if (got > model.bytes) throw IOException("the model file is too long")
                        out.write(buffer, 0, n)
                        val percent = (got * 100 / model.bytes).toInt()
                        if (percent != shown) progress(percent.also { shown = it })
                        if (!keepGoing()) return false
                    }
                }
            }
            if (got != model.bytes) throw IOException("the download stopped early")
            return true
        } finally {
            connection.disconnect()
        }
    }

    private fun open(from: URL, start: Long): HttpURLConnection {
        var url = from
        repeat(5) {
            if (url.protocol != "https" && !(BuildConfig.DEBUG && url.host == "127.0.0.1")) throw IOException("only https")
            val connection = url.openConnection() as HttpURLConnection
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 15_000
            connection.readTimeout = 30_000
            if (start > 0) connection.setRequestProperty("Range", "bytes=$start-")
            if (connection.responseCode !in 300..399) return connection
            url = URL(url, connection.getHeaderField("Location") ?: throw IOException("bad redirect"))
            connection.disconnect()
        }
        throw IOException("too many redirects")
    }

    private companion object {
        const val SPARE = 500_000_000L
    }
}
