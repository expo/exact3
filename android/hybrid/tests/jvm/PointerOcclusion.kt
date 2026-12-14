package exact.android

import java.io.DataInputStream

/** Replay the app's actual deltas in order, including the revision that covered the target. */
fun main(args: Array<String>) {
    val scene = SceneState()
    val input = DataInputStream(System.`in`.buffered())
    repeat(input.readInt()) {
        val bytes = ByteArray(input.readInt())
        input.readFully(bytes)
        scene.applyDelta(bytes)
    }
    val x = args[1].toFloat()
    val y = args[2].toFloat()
    fun report(id: Int, generation: Int) = println("$id $generation")
    when (args[0]) {
        "clean" -> hitTestScene(scene, 0, { null }, x, y).run {
            report(pressableId, pressableGen)
        }
        "transparent" -> exact.android.transparent.hitTestScene(scene, 0, { null }, x, y).run {
            report(pressableId, pressableGen)
        }
        "overflow" -> exact.android.overflow.hitTestScene(scene, 0, { null }, x, y).run {
            report(pressableId, pressableGen)
        }
        "exposed" -> exact.android.exposed.hitTestScene(scene, 0, { null }, x, y).run {
            report(pressableId, pressableGen)
        }
        else -> error("Unknown hit-test variant ${args[0]}")
    }
}
