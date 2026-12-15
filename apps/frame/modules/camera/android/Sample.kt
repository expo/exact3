package exact.local.camera

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Shader

/** The same color target as the iOS sample, available without camera permission. */
internal fun sampleScene(): Bitmap {
    val image = Bitmap.createBitmap(900, 1200, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(image)
    val ink = Paint(Paint.ANTI_ALIAS_FLAG)
    fun gradient(top: Int, bottom: Int, y: Int, height: Int) {
        ink.shader = LinearGradient(0f, y.toFloat(), 0f, (y + height).toFloat(),
            top or 0xff000000.toInt(), bottom or 0xff000000.toInt(), Shader.TileMode.CLAMP)
        canvas.drawRect(0f, y.toFloat(), 900f, (y + height).toFloat(), ink)
        ink.shader = null
    }
    fun shape(color: Int, vararg points: Int) {
        ink.color = color or 0xff000000.toInt()
        val path = Path()
        path.moveTo(points[0].toFloat(), points[1].toFloat())
        for (i in 2 until points.size step 2) path.lineTo(points[i].toFloat(), points[i + 1].toFloat())
        path.close()
        canvas.drawPath(path, ink)
    }

    gradient(0xF89578, 0xFFE7A4, 0, 662)
    ink.color = 0xFFFF4F27.toInt()
    canvas.drawCircle(568f, 324f, 150f, ink)
    for ((x, y) in listOf(211 to 310, 268 to 256, 322 to 292)) {
        shape(0x382D44, x - 25, y - 10, x - 5, y - 5, x, y, x + 6, y - 9,
            x + 25, y - 16, x + 9, y - 5, x, y + 7)
    }
    shape(0xCD7180, 0, 498, 218, 411, 327, 462, 408, 439, 492, 490, 553, 483, 677, 418, 768, 451,
        900, 390, 900, 670, 0, 670)
    shape(0x92557D, 0, 519, 164, 487, 225, 514, 335, 493, 429, 551, 538, 580, 715, 492, 753, 496,
        900, 445, 900, 670, 0, 670)
    shape(0x574675, 0, 396, 142, 487, 192, 501, 260, 559, 369, 578, 468, 640, 557, 646, 740, 541,
        900, 518, 900, 670, 0, 670)
    shape(0x28375A, 0, 490, 105, 522, 169, 585, 268, 605, 431, 668, 0, 668)
    shape(0x29394F, 900, 485, 834, 537, 792, 584, 692, 612, 628, 668, 900, 668)
    gradient(0x5BC1B6, 0x056577, 662, 538)
    for (i in 0 until 24) {
        val y = 665 + i * 9 + i * i / 2
        val x = 529 + i * 53 % 89
        val half = 55 + i * 11 % 90
        shape(if (i < 12) 0xFFE69D else 0xFBA26A, x - half, y, x + half, y - 2,
            x + half / 2, y + 6, x - half * 3 / 5, y + 8)
    }
    shape(0x144059, 0, 670, 398, 670, 220, 689, 306, 698, 155, 706, 211, 726, 0, 777)
    shape(0x22506B, 900, 670, 671, 670, 783, 687, 729, 697, 900, 732)
    shape(0xFEF3CC, 325, 638, 325, 812, 207, 812)
    shape(0xFF6336, 337, 676, 408, 810, 337, 810)
    shape(0x172F41, 189, 824, 430, 824, 384, 851, 225, 851)
    shape(0x96D8C5, 190, 859, 438, 856, 231, 869)
    shape(0xFCDE9E, 262, 884, 350, 879, 313, 890, 357, 905, 257, 901)
    shape(0x0A4957, 0, 911, 85, 939, 181, 1029, 320, 1084, 425, 1200, 0, 1200)
    shape(0x152E3E, 900, 803, 814, 882, 791, 975, 658, 1028, 592, 1097, 423, 1158, 402, 1200, 900, 1200)
    shape(0x10293B, 0, 948, 83, 980, 156, 1090, 342, 1155, 408, 1200, 0, 1200)
    return image
}
