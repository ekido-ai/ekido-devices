package xyz.ekido.app

import android.os.Build
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

data class Condition(val charging: Boolean, val unmetered: Boolean, val percent: Int, val temperature: Int) {
    fun json() = JSONObject().put("charging", charging).put("unmetered", unmetered).put("battery_percent", percent).put("battery_temp_dc", temperature)
}

data class Model(val sha256: String, val bytes: Long, val url: String)

class Piece(val id: String, val lease: Int, val label: String, val deadlineSeconds: Int, val maxTokens: Int, val model: Model, val prompts: List<String>)

data class Earned(val rows: Long, val milliPaise: Long)

data class Me(val today: Earned, val week: Earned, val total: Earned)

/** The server said no. [code] is one from docs/api/devices-v1.md. */
class Refused(val status: Int, val code: String) : Exception("$status $code")

/** The calls in docs/api/devices-v1.md. Every one is signed with the phone's own key. */
class Api(private val store: Store) {
    fun join(invite: String) {
        val body = JSONObject().put("invite", invite.trim().lowercase()).put("public_key", Core.publicKey(store.seed())).put("platform", "android")
            .put("app_version", BuildConfig.VERSION_NAME).put("hardware", "${Build.MANUFACTURER} ${Build.MODEL}, Android ${Build.VERSION.RELEASE}".take(120))
        store.deviceId = call("POST", "/v1/devices/join", body, device = "new")!!.getString("device_id")
    }

    fun me(): Me {
        val answer = call("GET", "/v1/devices/me")!!
        fun part(name: String) = answer.getJSONObject(name).let { Earned(it.getLong("rows"), it.getLong("milli_paise")) }
        return Me(part("today"), part("week"), part("total"))
    }

    /** The next piece. [held] are the pieces this phone already has in hand. */
    fun lease(condition: Condition, models: List<String>, held: List<Piece> = emptyList()): Piece? {
        val body = JSONObject().put("condition", condition.json()).put("models", JSONArray(models))
        if (held.isNotEmpty()) body.put("held", JSONArray(held.map { it.id }))
        val answer = call("POST", "/v1/work/lease", body) ?: return null
        val rows = answer.getJSONArray("rows")
        val model = answer.getJSONObject("model")
        return Piece(
            answer.getString("piece_id"), answer.getInt("lease"), answer.getString("label"), answer.getInt("deadline_seconds"), answer.getInt("max_tokens"),
            Model(model.getString("sha256"), model.getLong("bytes"), model.getString("url")),
            List(rows.length()) { rows.getJSONObject(it).getString("prompt") },
        )
    }

    fun finish(piece: Piece, answers: List<String>, tokens: IntArray, milliseconds: Long, condition: Condition) {
        val rows = JSONArray(answers.mapIndexed { i, text -> JSONObject().put("index", i).put("text", text).put("tokens", tokens[i]) })
        call("POST", "/v1/work/${piece.id}/result", JSONObject().put("lease", piece.lease).put("answers", rows)
            .put("milliseconds", milliseconds).put("condition", condition.json()))
    }

    fun release(piece: Piece, reason: String) {
        call("POST", "/v1/work/${piece.id}/release", JSONObject().put("lease", piece.lease).put("reason", reason))
    }

    private fun call(method: String, path: String, body: JSONObject? = null, device: String = store.deviceId ?: throw Refused(401, "NOT_JOINED"), again: Boolean = true): JSONObject? {
        val data = body?.toString()?.toByteArray() ?: ByteArray(0)
        val time = System.currentTimeMillis() / 1000 + store.clockOffset
        val (nonce, signature) = checkNotNull(Core.sign(store.seed(), method, path, time, data)).split(" ")
        val connection = URL(BuildConfig.SERVER + path).openConnection() as HttpURLConnection
        try {
            connection.requestMethod = method
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 15_000
            connection.readTimeout = 30_000
            connection.setRequestProperty("X-Ekido-Device", device)
            connection.setRequestProperty("X-Ekido-Time", time.toString())
            connection.setRequestProperty("X-Ekido-Nonce", nonce)
            connection.setRequestProperty("X-Ekido-Signature", signature)
            if (body != null) {
                connection.setRequestProperty("Content-Type", "application/json")
                connection.doOutput = true
                connection.setFixedLengthStreamingMode(data.size)
                connection.outputStream.use { it.write(data) }
            }
            val status = connection.responseCode
            if (status == 401 && again && connection.date > 0) {
                // The phone's clock may be wrong: take the server's time and try once more.
                store.clockOffset = (connection.date - System.currentTimeMillis()) / 1000
                return call(method, path, body, device, again = false)
            }
            val text = (if (status < 400) connection.inputStream else connection.errorStream)?.use { read(it) } ?: ""
            if (status >= 400) throw Refused(status, runCatching { JSONObject(text).getString("error") }.getOrDefault("UNKNOWN"))
            return if (text.isEmpty()) null else JSONObject(text)
        } catch (e: JSONException) {
            throw IOException("unreadable answer", e)
        } finally {
            connection.disconnect()
        }
    }

    private fun read(input: InputStream): String {
        val out = ByteArrayOutputStream()
        val buffer = ByteArray(16 * 1024)
        while (true) {
            val n = input.read(buffer)
            if (n < 0) return out.toString("UTF-8")
            out.write(buffer, 0, n)
            if (out.size() > 4_000_000) throw IOException("answer too long")
        }
    }
}
