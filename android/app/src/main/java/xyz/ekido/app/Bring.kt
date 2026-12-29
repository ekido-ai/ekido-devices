package xyz.ekido.app

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.File
import java.io.IOException
import org.json.JSONArray
import org.json.JSONObject

/** One example: what goes in and the right answer. [test] is set only when the file says itself which rows are for the test. */
data class Example(val input: String, val answer: String, val test: Boolean? = null)

/** An example as it will be sent, and what was taken out of it by kind (PHONE, NAME and so on). */
data class Clean(val input: String, val answer: String, val removed: Map<String, Int>)

enum class Wrong { TOO_FEW, TOO_FEW_TEST, NO_TRAIN, EMPTY, LONG, LABEL, LEAK, COLUMNS, QUOTE, NO_ROWS, TOO_MANY }
data class Fault(val what: Wrong, val row: Int = 0)

/**
 * A customer's examples, from the file to the upload. The raw rows stay on this phone: names, numbers and addresses are taken out here,
 * by the same Rust code the site uses (ekido-web/pii), and only the cleaned rows are sent. The checks are the Platform's own, made early.
 */
object Bring {
    const val TEST_ROWS = 20
    const val ROWS = 40
    private const val CELL = 8_000
    private const val MOST = 20_000

    /** RFC 4180: quoted fields, doubled quotes, commas and line ends inside quotes. Null when a quote is never closed. */
    fun cells(text: String): List<List<String>>? {
        val rows = mutableListOf<List<String>>()
        var row = mutableListOf<String>()
        val cell = StringBuilder()
        var quoted = false
        val s = text.removePrefix("\uFEFF")
        fun endCell() { row += cell.toString(); cell.clear() }
        fun endRow() { endCell(); if (row.any { it.isNotBlank() }) rows += row; row = mutableListOf() }
        var i = 0
        while (i < s.length) {
            val c = s[i]
            when {
                quoted && c == '"' && s.getOrNull(i + 1) == '"' -> { cell.append('"'); i++ }
                quoted && c == '"' -> quoted = false
                quoted -> cell.append(c)
                c == '"' && cell.isEmpty() -> quoted = true
                c == ',' -> endCell()
                c == '\n' || c == '\r' -> { if (c == '\r' && s.getOrNull(i + 1) == '\n') i++; endRow() }
                else -> cell.append(c)
            }
            i++
        }
        if (quoted) return null
        endRow()
        return rows
    }

    /** The task's two columns, and "split" when the file has one. */
    fun read(text: String, task: Task): Pair<List<Example>, Fault?> {
        val rows = cells(text) ?: return emptyList<Example>() to Fault(Wrong.QUOTE)
        if (rows.size < 2) return emptyList<Example>() to Fault(Wrong.NO_ROWS)
        val head = rows[0].map { it.trim().lowercase() }
        val input = head.indexOf(task.input.lowercase())
        val answer = head.indexOf(task.answer.lowercase())
        val split = head.indexOf("split")
        if (input < 0 || answer < 0) return emptyList<Example>() to Fault(Wrong.COLUMNS)
        if (rows.size > MOST) return emptyList<Example>() to Fault(Wrong.TOO_MANY)
        return rows.drop(1).map { r -> Example(r.getOrElse(input) { "" }.trim(), r.getOrElse(answer) { "" }.trim(), if (split < 0) null else r.getOrElse(split) { "" }.trim().equals("test", ignoreCase = true)) } to null
    }

    /** Training rows and test rows. Without the file's own split every fifth row is kept back, and never fewer than the Platform needs. */
    fun <T> parted(rows: List<Example>, values: List<T>): Pair<List<T>, List<T>> {
        val test = if (rows.any { it.test != null }) rows.map { it.test == true } else {
            val count = maxOf(TEST_ROWS, rows.size / 5).coerceAtMost(rows.size)
            rows.indices.map { (it + 1L) * count / rows.size > it.toLong() * count / rows.size }  // spread evenly over the file
        }
        return values.filterIndexed { i, _ -> !test[i] } to values.filterIndexed { i, _ -> test[i] }
    }

    fun faults(rows: List<Example>, values: List<Clean>, task: Task): List<Fault> {
        val own = rows.any { it.test != null }
        if (!own && rows.size < ROWS) return listOf(Fault(Wrong.TOO_FEW))
        val (train, test) = parted(rows, values)
        val out = mutableListOf<Fault>()
        if (train.isEmpty()) out += Fault(Wrong.NO_TRAIN)
        if (test.size < TEST_ROWS) out += Fault(Wrong.TOO_FEW_TEST)
        val labels = task.labels.map { it.lowercase() }.toSet()
        values.forEachIndexed { i, v ->
            when {
                v.input.isBlank() || v.answer.isBlank() -> out += Fault(Wrong.EMPTY, i + 1)
                v.input.length > CELL || v.answer.length > CELL -> out += Fault(Wrong.LONG, i + 1)
                labels.isNotEmpty() && v.answer.trim().lowercase() !in labels -> out += Fault(Wrong.LABEL, i + 1)
            }
        }
        val seen = train.mapTo(HashSet()) { it.input.trim().lowercase() }
        val both = test.count { it.input.trim().lowercase() in seen }
        if (both > 0) out += Fault(Wrong.LEAK, both)
        return out
    }

    /** Takes personal details out. The answer is left alone when it can only be one of the task's labels. Slow for a long file: not on the main thread. */
    fun clean(rows: List<Example>, task: Task): List<Clean> = rows.map { row ->
        val removed = mutableMapOf<String, Int>()
        val input = strip(row.input, removed)
        Clean(input, if (task.labels.isEmpty()) strip(row.answer, removed) else row.answer, removed)
    }

    private fun strip(text: String, removed: MutableMap<String, Int>): String {
        if (text.isEmpty()) return text
        val answer = JSONObject(String(Core.strip(text.toByteArray()) ?: throw IOException("the personal details could not be checked")))
        val spans = answer.getJSONArray("spans")
        for (i in 0 until spans.length()) removed.merge(spans.getJSONObject(i).getString("type"), 1, Int::plus)
        return answer.getString("redacted")
    }
}

/** What was brought for one task so far. It is kept on the phone, outside backups, so that signing in or a call doesn't lose it. */
class Draft(context: Context, val task: String) {
    private val file = File(context.noBackupFilesDir, "draft-${task.filter { it.isLetterOrDigit() || it == '-' }}.json")
    var rows by mutableStateOf(load())
        private set

    fun set(rows: List<Example>) {
        this.rows = rows
        if (rows.isEmpty()) { file.delete(); return }
        val list = JSONArray()
        rows.forEach { list.put(JSONArray().put(it.input).put(it.answer).put(it.test ?: JSONObject.NULL)) }
        runCatching { file.writeText(list.toString()) }
    }

    private fun load(): List<Example> = runCatching {
        val list = JSONArray(file.readText())
        List(list.length()) { i -> list.getJSONArray(i).let { Example(it.getString(0), it.getString(1), if (it.isNull(2)) null else it.getBoolean(2)) } }
    }.getOrDefault(emptyList())

    companion object {
        /** The tasks with examples waiting, and how many. */
        fun open(context: Context): List<Pair<String, Int>> = context.noBackupFilesDir.listFiles().orEmpty().filter { it.name.startsWith("draft-") }.sortedByDescending { it.lastModified() }
            .mapNotNull { f -> f.name.removePrefix("draft-").removeSuffix(".json").let { id -> Draft(context, id).rows.size.takeIf { it > 0 }?.let { id to it } } }

        /** On signing out, nothing of the last person stays on the phone. */
        fun forgetAll(context: Context) {
            context.noBackupFilesDir.listFiles().orEmpty().filter { it.name.startsWith("draft-") }.forEach { it.delete() }
            Asked.forget(context)
        }
    }
}

data class Question(val task: String, val text: String, val answer: String)

/** The last few things asked on this phone. They stay on it, outside backups. */
object Asked {
    private const val MOST = 4
    private fun file(context: Context) = File(context.noBackupFilesDir, "asked.json")

    fun last(context: Context): List<Question> = runCatching {
        val list = JSONArray(file(context).readText())
        List(list.length()) { i -> list.getJSONArray(i).let { Question(it.getString(0), it.getString(1), it.getString(2)) } }
    }.getOrDefault(emptyList())

    fun add(context: Context, new: Question): List<Question> {
        val all = (listOf(new) + last(context).filter { it.task != new.task || it.text != new.text }).take(MOST)
        runCatching { file(context).writeText(JSONArray().apply { all.forEach { put(JSONArray().put(it.task).put(it.text).put(it.answer)) } }.toString()) }
        return all
    }

    fun forget(context: Context) { file(context).delete() }
}
