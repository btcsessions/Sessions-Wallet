package io.btcsessions.alerts

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Shows a reminder the wallet scheduled earlier (see [Alerts.schedule]), and
 * sets the waiting ones again after the phone restarts. It reads only what
 * the wallet stored for it: no keys, no network.
 */
class DueReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val ctx = context.applicationContext
        when (intent.action) {
            ACTION_DUE -> intent.getStringExtra(EXTRA_KEY)?.let { Alerts.due(ctx, it) }
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> Alerts.rearm(ctx)
        }
    }
}
