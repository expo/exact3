package exact.android

import android.graphics.Canvas

internal const val INLINE_PARAGRAPHS = false
internal typealias PlanTextMeasurer = TextMeasurer

internal fun SceneState.paragraphText(node: SceneNode): String = node.text

internal fun CanvasPrimitives.drawParagraph(canvas: Canvas, scene: SceneState, node: SceneNode, width: Float, ink: Int) {}
