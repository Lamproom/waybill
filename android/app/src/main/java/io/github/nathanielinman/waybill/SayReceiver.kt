package io.github.nathanielinman.waybill

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.widget.Toast
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.RemoteInput
import java.io.IOException
import java.util.UUID
import javax.net.ssl.SSLException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * A notification's button: its words go to the desk as if typed on the
 * `/` line with the card open ("rule 10% for the first week").
 */
class SayReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val card = intent.getStringExtra(Notices.EXTRA_CARD) ?: return
        var words = intent.getStringExtra(Notices.EXTRA_WORDS) ?: return
        val typed = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(Notices.REPLY)
        if (typed != null) words = "$words ${typed.toString().trim()}"
        val notice = intent.getIntExtra(Notices.EXTRA_NOTICE, 0)
        // Made with the notification, so a second press after a lost answer
        // is the same request; another ruling typed into it is not.
        val ask = intent.getStringExtra(Notices.EXTRA_ID).orEmpty()
        val id = UUID.nameUUIDFromBytes("$ask $words".toByteArray()).toString()
        val pairing = Store.pairing(ctx) ?: return
        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            // Android gives a button's receiver a minute and a typed reply's
            // ten seconds; the same press again is the same request, so
            // giving up early does nothing twice.
            val result = runCatching {
                withTimeoutOrNull(if (typed != null) SHORT_PATIENCE else PATIENCE) { Api(pairing).ask { say(words, card, id) } }
                    ?: throw IOException("The desk took too long to answer.")
            }
            withContext(Dispatchers.Main) {
                result.onSuccess {
                    NotificationManagerCompat.from(ctx).cancel(notice)
                    Toast.makeText(ctx, it.result ?: it.said, Toast.LENGTH_SHORT).show()
                    Watch.now(ctx)
                }.onFailure {
                    val why = it.message ?: "The desk did not take it."
                    // Words that left and got no answer may be done by now.
                    val sent = when (it) {
                        is ApiError, is SSLException -> false
                        is Unreachable -> it.sent
                        else -> true
                    }
                    Notices.giveBack(ctx, card, words, why, ask, sent)
                    Toast.makeText(ctx, why, Toast.LENGTH_LONG).show()
                    // Done after all, or an old button on a card already
                    // settled: bring the notifications up to date.
                    Watch.now(ctx)
                }
                pending.finish()
            }
        }
    }

    private companion object {
        const val PATIENCE = 45_000L
        const val SHORT_PATIENCE = 8_000L
    }
}
