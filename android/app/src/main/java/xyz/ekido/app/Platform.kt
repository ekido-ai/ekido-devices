package xyz.ekido.app

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

data class Team(val id: String, val name: String, val role: String) { val manages get() = role != "member" }
data class Person(val email: String, val teams: List<Team>, val id: String = "")
data class Member(val id: String, val email: String, val role: String, val invited: Boolean)
data class Key(val id: String, val name: String, val mode: String, val prefix: String, val lastUsed: String?)
data class Task(val id: String, val title: String, val kind: String, val input: String, val answer: String, val labels: List<String>, val floor: Double, val terms: String)
/** A price for one set of examples. The amounts are in paise. */
data class Price(val id: String, val total: Long, val training: Long, val gst: Long, val minutes: Int, val terms: String)
/** What Razorpay needs to take the payment. [key] is its public key, not a secret. */
data class Order(val id: String, val gateway: String, val key: String, val paise: Long, val currency: String)
data class Paid(val status: String, val job: String?, val error: String?)
data class Plan(val id: String, val name: String, val totalPaise: Long, val jobs: Int, val requests: Int, val seats: Int)

data class Job(
    val id: String, val task: String?, val title: String?, val stage: String, val done: Int, val total: Int?, val moved: Int,
    val floor: Double?, val score: Double?, val passed: Boolean?, val ready: Boolean, val serving: String?, val servingKey: String?,
    val waiting: Boolean, val speed: Double?, val checked: Int?, val toCheck: Int?, val payment: String?, val paise: Long, val finished: String?, val order: String?,
) {
    val running get() = stage == "starting" || stage == "training" || stage == "checking"
    /** How far the step it is in has come, or null when nobody can tell. */
    val part: Float? get() = when {
        stage == "training" && (total ?: 0) > 0 -> (done.toFloat() / total!!).coerceIn(0f, 1f)
        stage == "checking" && (toCheck ?: 0) > 0 -> (checked!!.toFloat() / toCheck!!).coerceIn(0f, 1f)
        stage == "passed" -> 1f
        else -> null
    }
}

/** The Platform said no, or could not be reached (status 0). [message] is its own sentence, in English. */
class Trouble(val status: Int, val code: String, message: String) : IOException(message)

/** The account's calls: docs/api/v1.yaml in ekido-core. Blocking, so never on the main thread. */
class Platform(private val store: Store) {
    private val base = BuildConfig.SITE + "/sepolia/v1"

    fun sendLink(email: String) { call("POST", "/auth/email/start", JSONObject().put("email", email)) }

    /** Signs in with the one-time code from the email's link. */
    /** `code` is what [codeIn] found: a link's token, or the six digits, which count only together with the address they were sent to. */
    fun finishSignIn(code: String, email: String?): Person {
        val body = if (code.length == DIGITS) JSONObject().put("email", email ?: "").put("code", code) else JSONObject().put("token", code)
        return person(call("POST", "/auth/email/verify", body))
    }

    fun signOut() { call("POST", "/auth/logout") }
    fun me(): Person = person(call("GET", "/me"))
    /** This phone says, with its own key, that it belongs to `person`: it signs their account's id. The site then shows what it earns. */
    fun addThisPhone(person: Person, device: String) {
        val time = System.currentTimeMillis() / 1000 + store.clockOffset
        val (nonce, signature) = checkNotNull(Core.sign(store.seed(), "POST", "/v1/me/devices", time, person.id.toByteArray())).split(" ")
        call("POST", "/me/devices", JSONObject().put("device_id", device).put("time", time).put("nonce", nonce).put("signature", signature))
    }

    fun createTeam(name: String) { call("POST", "/orgs", JSONObject().put("name", name)) }

    fun members(team: String): List<Member> = JSONObject(call("GET", "/orgs/${id(team)}")).getJSONArray("members").map {
        Member(it.getString("user_id"), it.text("email") ?: "", it.getString("role"), it.text("status") == "invited")
    }
    fun invite(team: String, email: String, role: String) { call("POST", "/orgs/${id(team)}/members", JSONObject().put("email", email).put("role", role)) }
    fun remove(team: String, member: String) { call("DELETE", "/orgs/${id(team)}/members/${id(member)}") }

    fun keys(team: String): List<Key> = JSONArray(call("GET", "/orgs/${id(team)}/api-keys")).map {
        Key(it.getString("key_id"), it.getString("name"), it.getString("mode"), it.getString("prefix"), it.text("last_used_at"))
    }
    /** The new key itself. The Platform shows it only this once. */
    fun createKey(team: String, name: String, mode: String, scopes: List<String>): String =
        JSONObject(call("POST", "/orgs/${id(team)}/api-keys", JSONObject().put("name", name).put("mode", mode).put("scopes", JSONArray(scopes)))).getString("secret")
    fun revoke(team: String, key: String) { call("DELETE", "/orgs/${id(team)}/api-keys/${id(key)}") }

    fun tasks(): List<Task> = JSONArray(call("GET", "/recipes")).map {
        val columns = it.getJSONObject("columns")
        val labels = it.getJSONArray("labels")
        Task(it.getString("recipe_id"), it.getString("title"), it.getString("task"), columns.getString("input"), columns.getString("answer"),
            List(labels.length(), labels::getString), it.getDouble("floor"), it.getString("quality_terms"))
    }
    fun jobs(team: String): List<Job> = JSONArray(call("GET", "/orgs/${id(team)}/jobs")).map(::job)
    fun job(job: String): Job = job(JSONObject(call("GET", "/jobs/${id(job)}")))
    fun models(team: String): List<Job> = JSONArray(call("GET", "/orgs/${id(team)}/models")).map(::job).filter { it.ready && it.passed != false && it.stage != "refunded" && it.stage != "cancelled" }

    /** Sends the cleaned rows and gives back the id they are kept under. */
    fun upload(team: String, task: Task, train: List<Clean>, test: List<Clean>, removed: Map<String, Int>): String {
        fun rows(list: List<Clean>) = JSONArray().apply { list.forEach { put(JSONObject().put(task.input, it.input).put(task.answer, it.answer)) } }
        val body = JSONObject().put("recipe_id", task.id).put("train", rows(train)).put("test", rows(test)).put("redactions", JSONObject(removed))
        return JSONObject(call("POST", "/orgs/${id(team)}/datasets", body)).getString("dataset_id")
    }
    fun price(team: String, dataset: String): Price = JSONObject(call("POST", "/orgs/${id(team)}/quotes", JSONObject().put("dataset_id", dataset))).let {
        Price(it.getString("quote_id"), it.getLong("total_paise"), it.getLong("training_paise"), it.getLong("gst_paise"), it.optInt("eta_minutes"), it.optJSONObject("quality_terms")?.text("plain_words") ?: "")
    }
    fun pay(price: String): Order = JSONObject(call("POST", "/quotes/${id(price)}/orders")).let {
        Order(it.getString("order_id"), it.getString("gateway_order_id"), it.getString("key_id"), it.getLong("amount_paise"), it.getString("currency"))
    }
    fun order(order: String): Paid = JSONObject(call("GET", "/orders/${id(order)}")).let { Paid(it.getString("status"), it.text("job_id"), it.text("error")) }
    fun start(team: String, price: String): String = JSONObject(call("POST", "/orgs/${id(team)}/jobs", JSONObject().put("quote_id", price))).getString("job_id")

    fun plans(): List<Plan> = JSONObject(call("GET", "/plans")).getJSONArray("plans").map {
        Plan(it.getString("id"), it.getString("name"), it.getLong("monthly_total_paise"), it.getInt("jobs_included"), it.getInt("requests_included"), it.getInt("seats"))
    }
    fun plan(team: String): String = JSONObject(call("GET", "/orgs/${id(team)}/plan")).getString("plan")

    /** Asks a hosted model. Uses its own key, never the session. */
    fun ask(model: String, prompt: String, key: String): String =
        JSONObject(call("POST", "/models/${id(model)}/predict", JSONObject().put("inputs", JSONArray(listOf(prompt))), key)).getJSONArray("outputs").getString(0)

    fun deleteMe() { call("DELETE", "/me") }

    fun saveModel(model: String, to: OutputStream, progress: (Long, Long) -> Unit) = save("/models/${id(model)}/download", to, progress)
    fun saveInvoice(team: String, order: String, to: OutputStream) = save("/orgs/${id(team)}/invoices/${id(order)}", to) { _, _ -> }
    fun saveMyData(to: OutputStream) = save("/me/data-export", to) { _, _ -> }

    private fun save(path: String, to: OutputStream, progress: (Long, Long) -> Unit) = open("GET", path, null, null) { connection ->
        val size = connection.contentLengthLong
        var got = 0L
        connection.inputStream.use { input ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                to.write(buffer, 0, n)
                got += n
                progress(got, size)
            }
        }
        if (size >= 0 && got != size) throw IOException("the download stopped early")
    }

    private fun call(method: String, path: String, body: JSONObject? = null, key: String? = null): String = open(method, path, body, key) { read(it.inputStream) }

    private fun <T> open(method: String, path: String, body: JSONObject?, key: String?, use: (HttpURLConnection) -> T): T {
        val connection = URL(base + path).openConnection() as HttpURLConnection
        val session = if (key == null) store.session else null
        try {
            connection.requestMethod = method
            connection.instanceFollowRedirects = false
            connection.connectTimeout = 15_000
            connection.readTimeout = 90_000
            if (key != null) connection.setRequestProperty("Authorization", "Bearer $key")
            if (session != null) connection.setRequestProperty("Cookie", "$COOKIE=$session")
            if (body != null) {
                val data = body.toString().toByteArray()
                connection.setRequestProperty("Content-Type", "application/json")
                connection.doOutput = true
                connection.setFixedLengthStreamingMode(data.size)
                connection.outputStream.use { it.write(data) }
            }
            val status = connection.responseCode
            if (status !in 200..299) throw trouble(status, connection)
            if (key == null) connection.headerFields.filterKeys { it.equals("Set-Cookie", ignoreCase = true) }.values.flatten().forEach {
                if (it.startsWith("$COOKIE=")) store.session = it.substringAfter('=').substringBefore(';').trim('"').ifEmpty { null }
            }
            return use(connection)
        } catch (e: Trouble) {
            // The session ended, or was ended elsewhere.
            if (e.status == 401 && session != null && session == store.session) store.session = null
            throw e
        } catch (e: JSONException) {
            throw IOException("unreadable answer", e)
        } finally {
            connection.disconnect()
        }
    }

    private fun trouble(status: Int, connection: HttpURLConnection): Trouble {
        val answer = runCatching { JSONObject(read(connection.errorStream)) }.getOrNull()
        val inner = answer?.optJSONObject("error")
        return Trouble(status, inner?.text("code") ?: answer?.text("error") ?: "HTTP_$status", answer?.text("detail") ?: inner?.text("message") ?: "HTTP $status")
    }

    private fun read(input: InputStream?): String {
        val bytes = input?.use { it.readBytesUpTo(4_000_000) } ?: return ""
        return String(bytes)
    }

    private fun person(text: String): Person {
        val answer = JSONObject(text)
        return Person(answer.text("email") ?: "", answer.getJSONArray("orgs").map { Team(it.getString("org_id"), it.getString("name"), it.getString("role")) }, answer.text("user_id") ?: "")
    }

    private fun job(it: JSONObject): Job {
        val quality = it.optJSONObject("quality")
        val timing = it.optJSONObject("timing")
        val check = timing?.optJSONObject("check_progress")
        val payment = it.optJSONObject("payment")
        return Job(
            it.text("job_id") ?: it.getString("model_id"), it.text("recipe_id"), it.text("recipe_title"), it.getString("stage"), it.optInt("steps_done"), it.whole("total_steps"), it.optInt("moved_devices"),
            quality?.real("floor"), quality?.real("score"), if (quality == null || quality.isNull("passed")) null else quality.getBoolean("passed"),
            it.optBoolean("model_ready"), it.text("serving"), it.text("serving_key"),
            timing?.optBoolean("waiting_for_device") ?: false, timing?.real("steps_per_second"), check?.whole("done"), check?.whole("total"),
            payment?.text("status"), payment?.optLong("amount_paise") ?: 0, it.text("finished_at"), payment?.text("order_id"),
        )
    }

    private fun id(value: String): String = URLEncoder.encode(value, "UTF-8").replace("+", "%20")
    private fun JSONObject.text(name: String): String? = if (isNull(name)) null else opt(name) as? String
    private fun JSONObject.whole(name: String): Int? = if (isNull(name)) null else optInt(name)
    private fun JSONObject.real(name: String): Double? = if (isNull(name)) null else optDouble(name)
    private fun <T> JSONArray.map(make: (JSONObject) -> T): List<T> = List(length()) { make(getJSONObject(it)) }

    companion object {
        const val COOKIE = "ekido_session"

        /** The one-time code in a sign-in link, or null when the text holds no link of ours. The text may have more around it. */
        const val DIGITS = 6

        /** The six digits someone typed (spaces allowed), or the token of a sign-in link anywhere in the text. */
        fun codeIn(text: String?): String? = text?.filterNot { it.isWhitespace() }?.takeIf { t -> t.length == DIGITS && t.all { it in '0'..'9' } } ?: tokenIn(text)

        fun tokenIn(text: String?): String? =
            Regex(Regex.escape(BuildConfig.SITE) + "/login/verify\\?token=([A-Za-z0-9_-]{16,200})").find(text ?: "")?.groupValues?.get(1)

        private val PROMPTS = mapOf(
            "ticket-sorter-hinglish" to listOf("Sort this customer support ticket into exactly one category: complaint, order, question, refund or other.", "Ticket", "Category", "Mera refund abhi tak nahi aaya"),
            "invoice-fields" to listOf("Extract vendor, invoice_no, date, total and gstin from this invoice as JSON.", "Invoice", "JSON", "Sharma Traders, Invoice INV-102, 12/11/2026, Total Rs 4,500, GSTIN 27ABCDE1234F1Z5"),
            "product-descriptions" to listOf("Write a short, friendly product description from these details.", "Product", "Description", "name: t-shirt; material: cotton; colour: navy; size: L; feature: ribbed collar"),
            "faq-bot-hinglish" to listOf("Answer the customer's question for the clinic, in the language they used.", "Question", "Answer", "Clinic kitne baje khulta hai?"),
            "review-sentiment" to listOf("Is this review positive, negative or neutral? Answer with one word.", "Review", "Sentiment", "Delivery late thi par product accha hai"),
        )

        fun example(task: String?): String = PROMPTS[task]?.get(3) ?: ""

        /** A model was trained on its task's own prompt, so a plain sentence is put into that shape (the site does the same: try-model.ts). */
        fun prompt(task: String?, value: String): String = PROMPTS[task]?.let { (ask, input, answer) -> "$ask\n$input: ${value.trim()}\n$answer:" } ?: value.trim()
    }
}

/** The whole stream, unless it is longer than anything that belongs here. */
fun InputStream.readBytesUpTo(most: Int): ByteArray {
    val out = java.io.ByteArrayOutputStream()
    val buffer = ByteArray(16 * 1024)
    while (true) {
        val n = read(buffer)
        if (n < 0) return out.toByteArray()
        out.write(buffer, 0, n)
        if (out.size() > most) throw IOException("too long")
    }
}
