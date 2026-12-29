package xyz.ekido.app

/** The shared Rust core: `android/native/src/lib.rs`. */
object Core {
    init { System.loadLibrary("ekido") }

    @JvmStatic external fun newSeed(): ByteArray?
    @JvmStatic external fun publicKey(seed: ByteArray): String?
    @JvmStatic external fun sign(seed: ByteArray, method: String, path: String, time: Long, body: ByteArray): String?
    @JvmStatic external fun fileMatches(path: String, sha256: String, bytes: Long): Boolean
}

/** The model engine: `android/engine/engine.cpp`. Only the work thread uses it, apart from [stop]. */
object Engine {
    init { System.loadLibrary("ekidoengine") }

    @JvmStatic external fun supported(): Boolean
    @JvmStatic external fun load(path: String): Long
    @JvmStatic external fun run(model: Long, prompts: Array<ByteArray>, maxTokens: Int, tokens: IntArray): Array<ByteArray>?
    @JvmStatic external fun stop(stop: Boolean)
    @JvmStatic external fun free(model: Long)
}
