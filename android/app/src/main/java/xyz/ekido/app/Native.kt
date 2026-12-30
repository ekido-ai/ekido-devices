package xyz.ekido.app

/** The shared Rust core: `android/native/src/lib.rs`. */
object Core {
    init { System.loadLibrary("ekido") }

    @JvmStatic external fun newSeed(): ByteArray?
    @JvmStatic external fun publicKey(seed: ByteArray): String?
    @JvmStatic external fun sign(seed: ByteArray, method: String, path: String, time: Long, body: ByteArray): String?
    /** Takes personal details out of a text: `{"redacted": ..., "spans": [{"type": ...}]}`, all in UTF-8. The site runs the same code. */
    @JvmStatic external fun strip(text: ByteArray): ByteArray?
    @JvmStatic external fun fileMatches(path: String, sha256: String, bytes: Long): Boolean
}

/** The model engine: `android/engine/engine.cpp`. Only the work thread uses it, apart from [stop]. */
object Engine {
    init { System.loadLibrary("ekidoengine") }

    @JvmStatic external fun supported(): Boolean
    /** With [prepared], a file name to keep the prepared form under, it uses the phone's NPU when there is one it knows. */
    @JvmStatic external fun load(path: String, prepared: String?, tune: Boolean): Long
    /** How many rows to answer together. */
    @JvmStatic external fun rows(model: Long): Int
    @JvmStatic external fun npu(model: Long): Boolean
    @JvmStatic external fun run(model: Long, prompts: Array<ByteArray>, maxTokens: Int, tokens: IntArray): Array<ByteArray>?
    /** How many tokens the running call has written. Through [Live.written], which knows whether the model is still open. */
    @JvmStatic external fun written(model: Long): Int
    @JvmStatic external fun stop(stop: Boolean)
    @JvmStatic external fun free(model: Long)
}
