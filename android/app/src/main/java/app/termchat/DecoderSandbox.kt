package app.termchat

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.IBinder
import android.os.SharedMemory
import app.termchat.engine.Picture
import java.io.IOException
import java.nio.ByteBuffer
import java.util.concurrent.Callable
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.Future
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

/**
 * Client side of the isolated decoder. It keeps one warm binding for thirty
 * seconds, never starts the service and never trusts the answer's dimensions.
 */
object DecoderSandbox {
    private const val CANNOT = "this image cannot be shown"
    private const val TIMEOUT_NS = 20_000_000_000L
    private const val IDLE_MS = 30_000L
    private const val MAX_OUTPUT_BYTES = DecoderService.MAX_SHOWN * DecoderService.MAX_SHOWN * 4

    private class CannotDecode : Exception()
    private class BadDecoder : Exception()

    private val lock = ReentrantLock()
    private val calls = Executors.newCachedThreadPool { task ->
        Thread(task, "image-decoder-call").apply { isDaemon = true }
    }
    private val idle = Executors.newSingleThreadScheduledExecutor { task ->
        Thread(task, "image-decoder-idle").apply { isDaemon = true }
    }
    private var idleClose: ScheduledFuture<*>? = null
    private var idleGeneration = 0L
    private var service: IDecoderService? = null
    private var connection: ServiceConnection? = null
    private var bindContext: Context? = null

    /** Decodes [bytes] and zeroes that array before returning, however decoding ends. */
    fun decode(context: Context, bytes: ByteArray, maxPixels: ULong): Picture = lock.withLock {
        idleClose?.cancel(false)
        idleClose = null
        idleGeneration += 1
        val deadline = System.nanoTime() + TIMEOUT_NS
        var input: SharedMemory? = null
        var output: SharedMemory? = null
        var inputMap: ByteBuffer? = null
        var outputMap: ByteBuffer? = null
        try {
            val inputMemory = SharedMemory.create("termchat-image-in", bytes.size)
            val outputMemory = SharedMemory.create("termchat-image-out", MAX_OUTPUT_BYTES)
            input = inputMemory
            output = outputMemory
            val inputMapping = inputMemory.mapReadWrite()
            inputMap = inputMapping
            inputMapping.put(bytes)
            val decoder = service ?: bind(context.applicationContext, deadline)
            val answer = callRemote(decoder, inputMemory, maxPixels, outputMemory, deadline)
            if (answer.size != DecoderService.ANSWER_FIELDS) throw BadDecoder()
            when (answer[0]) {
                0 -> Unit
                DecoderService.ERROR_CANNOT -> throw CannotDecode()
                else -> throw BadDecoder()
            }
            val width = answer[1]
            val height = answer[2]
            val length = answer[3]
            val expected = width.toLong() * height.toLong() * 4L
            if (width <= 0 || width > DecoderService.MAX_SHOWN ||
                height <= 0 || height > DecoderService.MAX_SHOWN ||
                length <= 0 || length > outputMemory.size || expected != length.toLong()
            ) {
                throw BadDecoder()
            }
            val outputMapping = outputMemory.mapReadWrite()
            outputMap = outputMapping
            val rgba = ByteArray(length)
            try {
                outputMapping.get(rgba)
            } finally {
                wipe(outputMapping, length)
            }
            Picture(width.toUInt(), height.toUInt(), rgba)
        } catch (_: CannotDecode) {
            throw IOException(CANNOT)
        } catch (_: Exception) {
            closeLocked()
            throw IOException(CANNOT)
        } finally {
            inputMap?.let { runCatching { wipe(it, bytes.size) } }
            inputMap?.let { runCatching { SharedMemory.unmap(it) } }
            outputMap?.let { runCatching { SharedMemory.unmap(it) } }
            input?.close()
            output?.close()
            bytes.fill(0)
            if (service != null) scheduleIdleCloseLocked()
        }
    }

    fun close() = lock.withLock {
        idleClose?.cancel(false)
        idleClose = null
        idleGeneration += 1
        closeLocked()
    }

    private fun callRemote(
        decoder: IDecoderService,
        input: SharedMemory,
        maxPixels: ULong,
        output: SharedMemory,
        deadline: Long,
    ): IntArray {
        val left = deadline - System.nanoTime()
        if (left <= 0) throw BadDecoder()
        val task: Future<IntArray> = try {
            calls.submit(Callable { decoder.decodeShared(input, maxPixels.toLong(), output) })
        } catch (_: RejectedExecutionException) {
            throw BadDecoder()
        }
        return try {
            task.get(left, TimeUnit.NANOSECONDS)
        } catch (_: InterruptedException) {
            task.cancel(true)
            Thread.currentThread().interrupt()
            throw BadDecoder()
        } catch (_: Exception) {
            task.cancel(true)
            throw BadDecoder()
        }
    }

    private fun bind(context: Context, deadline: Long): IDecoderService {
        val app = context.applicationContext
        val ready = CountDownLatch(1)
        var remote: IBinder? = null
        var failed = false
        val connected = object : ServiceConnection {
            override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
                remote = binder
                ready.countDown()
            }

            override fun onServiceDisconnected(name: ComponentName?) = Unit

            override fun onBindingDied(name: ComponentName?) {
                failed = true
                ready.countDown()
            }

            override fun onNullBinding(name: ComponentName?) {
                failed = true
                ready.countDown()
            }
        }
        val intent = Intent(app, DecoderService::class.java)
        if (!app.bindService(intent, connected, Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT)) {
            throw IOException(CANNOT)
        }
        var keep = false
        try {
            val left = deadline - System.nanoTime()
            if (left <= 0 || !ready.await(left, TimeUnit.NANOSECONDS)) throw IOException(CANNOT)
            if (failed) throw IOException(CANNOT)
            val bound = IDecoderService.Stub.asInterface(remote) ?: throw IOException(CANNOT)
            connection = connected
            bindContext = app
            service = bound
            keep = true
            return bound
        } finally {
            if (!keep) runCatching { app.unbindService(connected) }
        }
    }

    private fun scheduleIdleCloseLocked() {
        idleClose?.cancel(false)
        val generation = ++idleGeneration
        idleClose = idle.schedule(Runnable { closeIfCurrent(generation) }, IDLE_MS, TimeUnit.MILLISECONDS)
    }

    private fun closeIfCurrent(generation: Long) = lock.withLock {
        if (generation == idleGeneration) {
            idleClose = null
            closeLocked()
        }
    }

    private fun closeLocked() {
        connection?.let { connected ->
            bindContext?.let { context -> runCatching { context.unbindService(connected) } }
        }
        connection = null
        bindContext = null
        service = null
    }

    private fun wipe(buffer: ByteBuffer, bytes: Int) {
        buffer.position(0)
        val zeros = ByteArray(minOf(bytes, 8192))
        var left = bytes
        while (left > 0) {
            val chunk = minOf(left, zeros.size)
            buffer.put(zeros, 0, chunk)
            left -= chunk
        }
        buffer.position(0)
    }
}
