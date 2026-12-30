package xyz.ekido.app

import android.content.Context
import android.webkit.CookieManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.coroutines.cancellation.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** Runs a blocking call away from the screen, and gives back what went wrong instead of throwing it. */
suspend fun <T> attempt(call: () -> T): Result<T> = try {
    Result.success(withContext(Dispatchers.IO) { call() })
} catch (e: CancellationException) {
    throw e
} catch (e: Exception) {
    Result.failure(e)
}

/** What the screens share: who is signed in, and what the server last said about their team. Main thread only. */
class Account private constructor(private val context: Context) {
    val store = Store(context)
    val platform = Platform(store)

    var person by mutableStateOf<Person?>(null)
        private set
    /** Has a session, so it is signed in even while the server can't be reached. */
    var signedIn by mutableStateOf(store.session != null)
        private set
    var trouble by mutableStateOf<Throwable?>(null)
        private set
    var jobs by mutableStateOf<List<Job>?>(null)
        private set
    var models by mutableStateOf<List<Job>?>(null)
        private set
    private var chosen by mutableStateOf<String?>(null)
    val team: Team? get() = person?.teams?.let { teams -> teams.firstOrNull { it.id == chosen } ?: teams.firstOrNull() }

    fun choose(team: Team) { chosen = team.id; jobs = null; models = null }

    suspend fun refresh() {
        if (!signedIn) return
        attempt { platform.me() }.onSuccess { if (signedIn) person = it }.onFailure { failed(it); return }
        addThisPhone()
        val asked = team ?: run { trouble = null; return }
        attempt { platform.jobs(asked.id) to platform.models(asked.id) }
            .onSuccess { (j, m) -> if (signedIn && team?.id == asked.id) { jobs = j; models = m; trouble = null } }
            .onFailure { failed(it) }
    }

    /** A phone that earns shows up in its owner's account. Without an answer it is tried again the next time. */
    suspend fun addThisPhone() {
        val who = person?.takeIf { it.id.isNotEmpty() } ?: return
        val device = store.deviceId?.takeIf { it != store.added } ?: return
        attempt { platform.addThisPhone(who, device) }.onSuccess { store.added = device }
    }

    /** Shows the sign-in again when the server says the session is over. */
    fun failed(error: Throwable) {
        if (error is Trouble && error.status == 401 && store.session == null) clear() else trouble = error
    }

    /** Signs in with the six digits sent to `email`, or with a link. A link meant for someone else than the person who asked for it here is refused. */
    suspend fun signIn(code: String, email: String? = store.asked): Result<Person> {
        val asked = store.asked
        val result = attempt { platform.finishSignIn(code, email) }
        val who = result.getOrNull() ?: return result
        if (asked != null && !who.email.equals(asked, ignoreCase = true)) {
            attempt { platform.signOut() }
            clear()
            return Result.failure(Trouble(0, "OTHER_EMAIL", "This link is for ${who.email}, not for $asked."))
        }
        store.asked = null
        store.welcomed = true
        jobs = null
        models = null
        person = who
        signedIn = true
        return result
    }

    suspend fun signOut() {
        attempt { platform.signOut() }  // without a connection the phone still forgets the session
        clear()
    }

    fun clear() {
        store.forgetAccount()
        Draft.forgetAll(context)
        forgetSite()
        person = null
        jobs = null
        models = null
        trouble = null
        chosen = null
        signedIn = false
    }

    companion object {
        private var one: Account? = null
        fun of(context: Context): Account = one ?: Account(context.applicationContext).also { one = it }

        /** The session is lent to the site's pages inside the app only while one is open. */
        fun forgetSite() { runCatching { CookieManager.getInstance().removeAllCookies(null) } }
    }
}
