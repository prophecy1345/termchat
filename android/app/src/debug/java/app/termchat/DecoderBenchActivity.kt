package app.termchat

import android.os.Bundle
import android.os.Process
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import app.termchat.engine.decodePicture
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Debug-only decoder benchmark, started by scripts/t2_decoder_bench.sh. */
class DecoderBenchActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        lifecycleScope.launch {
            val line = runCatching { withContext(Dispatchers.IO) { bench() } }
                .getOrElse { "bench error=decode-failed" }
            Log.i(TAG, line)
            finish()
        }
    }

    private fun bench(): String {
        val path = intent.getStringExtra("path") ?: return "bench error=no-path"
        val rounds = intent.getIntExtra("rounds", 3).coerceAtLeast(1)
        val bytes = File(path).readBytes()
        val maxPixels = 40_000_000uL
        val mode = intent.getStringExtra("mode") ?: "both"
        Thread.sleep(300)
        Log.i(TAG, "bench begin file=${File(path).name} mode=$mode input=${bytes.size}")
        if (intent.getBooleanExtra("crash", false)) {
            DecoderSandbox.decode(applicationContext, bytes.copyOf(), maxPixels).rgba.fill(0)
            val crashed = runCatching { DecoderSandbox.decode(applicationContext, bytes.copyOf(), 0uL) }
            val recovered = runCatching { DecoderSandbox.decode(applicationContext, bytes.copyOf(), maxPixels) }
            recovered.getOrNull()?.rgba?.fill(0)
            DecoderSandbox.close()
            return "bench crash=survived app_pid=${Process.myPid()} crashed=${crashed.isFailure} recovered=${recovered.isSuccess}"
        }
        when (mode) {
            "direct" -> {
                val times = mutableListOf<Long>()
                var width = 0
                var height = 0
                repeat(rounds) {
                    val started = System.nanoTime()
                    val direct = decodePicture(bytes, maxPixels)
                    times += (System.nanoTime() - started) / 1_000_000
                    width = direct.width.toInt()
                    height = direct.height.toInt()
                    direct.rgba.fill(0)
                }
                return "bench mode=direct file=${File(path).name} input=${bytes.size} size=${width}x$height direct=${times.joinToString("/")}"
            }
            "sandbox" -> {
                val times = mutableListOf<Long>()
                var width = 0
                var height = 0
                repeat(rounds + 1) {
                    val input = bytes.copyOf()
                    val started = System.nanoTime()
                    val sandbox = DecoderSandbox.decode(applicationContext, input, maxPixels)
                    times += (System.nanoTime() - started) / 1_000_000
                    width = sandbox.width.toInt()
                    height = sandbox.height.toInt()
                    sandbox.rgba.fill(0)
                }
                if (!intent.getBooleanExtra("hold", false)) DecoderSandbox.close()
                return "bench mode=sandbox file=${File(path).name} input=${bytes.size} size=${width}x$height cold=${times.first()} warm=${times.drop(1).joinToString("/")}"
            }
            else -> {
                val direct = decodePicture(bytes, maxPixels)
                val sandbox = DecoderSandbox.decode(applicationContext, bytes.copyOf(), maxPixels)
                val same = direct.width == sandbox.width && direct.height == sandbox.height && direct.rgba.contentEquals(sandbox.rgba)
                val width = direct.width.toInt()
                val height = direct.height.toInt()
                direct.rgba.fill(0)
                sandbox.rgba.fill(0)
                DecoderSandbox.close()
                return "bench mode=both file=${File(path).name} input=${bytes.size} size=${width}x$height same=$same"
            }
        }
    }

    companion object {
        const val TAG = "DecoderBench"
    }
}
