package app.termchat

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * PLAN Q4: Android freezes a backgrounded app, and a frozen one runs no
 * timers. This alarm wakes it when the soonest reminder is due; [Model.alarm]
 * rings it and sets the next one: within ten minutes, later in deep sleep.
 * Gone after a restart of the phone: the next unlock rings what is due.
 */
class ReminderAlarm : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        (context.applicationContext as TermchatApp).model.alarm()
    }

    companion object {
        private fun pending(context: Context, n: Int) = PendingIntent.getBroadcast(
            context, n, Intent(context, ReminderAlarm::class.java), PendingIntent.FLAG_IMMUTABLE,
        )

        /** At [at] (Unix seconds), or none. An inexact alarm may come as late as 3/4 of
         *  the wait (18 h for a day), so a second one is held to 10 minutes, the least Android allows;
         *  that one waits while the phone dozes, where the first still comes. The
         *  later of the two finds nothing due. */
        fun arm(context: Context, at: ULong?) {
            val alarms = context.getSystemService(AlarmManager::class.java)
            if (at == null) {
                alarms.cancel(pending(context, 0))
                alarms.cancel(pending(context, 1))
                return
            }
            val ms = at.toLong() * 1000
            alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, ms, pending(context, 0))
            alarms.setWindow(AlarmManager.RTC_WAKEUP, ms, 10 * 60_000L, pending(context, 1))
        }
    }
}
