package app.termchat

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager

/**
 * ADR-079: the launcher icon the phone shows. One activity-alias per choice;
 * the enabled one lives in the system package state, not in our settings, so
 * a wipe leaves the icon as it was.
 */
enum class Disguise(val alias: String, val label: String, val small: Int) {
    // The old launcher component keeps its name: home-screen shortcuts survive updates.
    None("app.termchat.MainActivity", "termchat.app", R.drawable.ic_notification),
    Calculator("app.termchat.Calculator", "Calculator", R.drawable.ic_notification_calculator),
    Notes("app.termchat.Notes", "Notes", R.drawable.ic_notification_notes);

    companion object {
        fun current(context: Context): Disguise {
            val pm = context.packageManager
            return entries.drop(1).firstOrNull {
                pm.getComponentEnabledSetting(ComponentName(context, it.alias)) ==
                    PackageManager.COMPONENT_ENABLED_STATE_ENABLED
            } ?: None
        }

        fun use(context: Context, choice: Disguise) {
            val pm = context.packageManager
            // Enable the new one first: never a moment with no launcher icon.
            val order = listOf(choice) + entries.filter { it != choice }
            for (d in order) {
                val state = when {
                    d == choice && d == None -> PackageManager.COMPONENT_ENABLED_STATE_DEFAULT
                    d == choice -> PackageManager.COMPONENT_ENABLED_STATE_ENABLED
                    else -> PackageManager.COMPONENT_ENABLED_STATE_DISABLED
                }
                pm.setComponentEnabledSetting(ComponentName(context, d.alias), state, PackageManager.DONT_KILL_APP)
            }
        }
    }
}
