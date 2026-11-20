package exact.astra

object Native {
    init { System.loadLibrary("exact_android") }

    external fun create(plan: ByteArray, width: Float, height: Float, font: Float): Long
    external fun pendingCount(session: Long): Int
    external fun kind(session: Long, index: Int): Int
    external fun revision(session: Long, index: Int): Long
    external fun node(session: Long, index: Int): Int
    external fun generation(session: Long, index: Int): Int
    external fun text(session: Long, index: Int): String
    external fun x(session: Long, index: Int): Float
    external fun y(session: Long, index: Int): Float
    external fun width(session: Long, index: Int): Float
    external fun height(session: Long, index: Int): Float
    external fun enabled(session: Long, index: Int): Boolean
    external fun acknowledge(session: Long)
    external fun press(session: Long, revision: Long, node: Int, generation: Int)
    external fun close(session: Long)
}
