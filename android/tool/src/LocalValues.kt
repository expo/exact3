package exact.android.app

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Base64

/** The plan value encoding, with record fields in canonical name order. */
internal class Arguments(bytes: ByteArray) {
    private val input = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
    private fun tag(expected: Int) = require(input.get().toInt() == expected)
    private fun count(bound: Int) = input.int.also { require(it in 0..minOf(input.remaining(), bound)) }

    fun start(arity: Int) {
        tag(6)
        require(count(1) == if (arity == 0) 0 else 1)
        if (arity > 0) {
            tag(7)
            require(count(arity) == arity)
        }
    }
    fun end() = require(!input.hasRemaining())
    fun number(): Double {
        tag(0)
        return input.double.also { require(it.isFinite()) }
    }
    fun integer(): Long {
        val value = number()
        require(value in -9007199254740991.0..9007199254740991.0 && value.toLong().toDouble() == value)
        return value.toLong()
    }
    fun boolean(): Boolean {
        tag(1)
        return input.get().toInt().also { require(it in 0..1) } != 0
    }
    fun text(): String {
        tag(2)
        return ByteArray(count(Int.MAX_VALUE)).also { input.get(it) }.decodeToString(throwOnInvalidSequence = true)
    }
    fun bytes(): ByteArray {
        val value = text()
        val bytes = Base64.getDecoder().decode(value)
        require(Base64.getEncoder().encodeToString(bytes) == value)
        return bytes
    }
    fun <T> option(read: () -> T): T? = when (input.get().toInt()) {
        4 -> null
        5 -> read()
        else -> error("Expected option")
    }
    fun <T> list(max: Int, read: () -> T): List<T> {
        tag(6)
        return List(count(max)) { read() }
    }
    fun <T> record(fields: Int, read: () -> T): T {
        tag(7)
        require(count(fields) == fields)
        return read()
    }
}

internal class Answer {
    private val output = ByteArrayOutputStream()
    private val scratch = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN)
    private fun count(value: Int) {
        scratch.putInt(0, value)
        output.write(scratch.array(), 0, 4)
    }

    fun finish(): ByteArray = output.toByteArray()
    fun unit(value: Unit) = output.write(3)
    fun number(value: Double) {
        require(value.isFinite())
        output.write(0)
        scratch.putDouble(0, value)
        output.write(scratch.array())
    }
    fun integer(value: Long) {
        require(value in -9007199254740991L..9007199254740991L)
        number(value.toDouble())
    }
    fun boolean(value: Boolean) {
        output.write(1)
        output.write(if (value) 1 else 0)
    }
    fun text(value: String) {
        val bytes = value.encodeToByteArray(throwOnInvalidSequence = true)
        output.write(2)
        count(bytes.size)
        output.write(bytes)
    }
    fun bytes(value: ByteArray) {
        text(Base64.getEncoder().encodeToString(value))
    }
    fun <T : Any> option(value: T?, write: (T) -> Unit) {
        output.write(if (value == null) 4 else 5)
        if (value != null) write(value)
    }
    fun <T> list(value: List<T>, max: Int, write: (T) -> Unit) {
        require(value.size <= max)
        output.write(6)
        count(value.size)
        value.forEach(write)
    }
    fun record(fields: Int, write: () -> Unit) {
        output.write(7)
        count(fields)
        write()
    }
}
