package io.github.behzade.farcaster.mobile

import android.Manifest
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import io.github.behzade.farcaster.mobile.core.Machine

private const val ENABLED = "enabled"
internal val Context.alertPreferences get() = getSharedPreferences("session-alerts", Context.MODE_PRIVATE)
internal val Context.notifications get() = getSystemService(NotificationManager::class.java)
internal val Context.alertsEnabled get() = alertPreferences.getBoolean(ENABLED, false) && notifications.areNotificationsEnabled()

internal fun Context.openChatIntent(chat: ChatKey): PendingIntent {
    val intent = Intent().setClassName(this, "$packageName.SessionAlert")
        .setData(Uri.Builder().scheme("farcaster").authority("session")
            .appendPath(chat.machine).appendPath(chat.id.toString()).build())
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    return PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE)
}

internal fun Intent.alertTarget(context: Context): ChatKey? {
    if (component?.className != "${context.packageName}.SessionAlert" ||
        flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return null
    val path = data?.pathSegments ?: return null
    val id = path.getOrNull(1)?.toLongOrNull()?.takeIf { it > 0 } ?: return null
    return ChatKey(path.first(), id)
}

@Composable
internal fun SessionNotifications(machines: List<Machine>, visible: ChatKey?) {
    val context = LocalContext.current
    LifecycleResumeEffect(machines) {
        context.syncAlertService(machines.isNotEmpty())
        onPauseOrDispose {}
    }
    LifecycleResumeEffect(visible) {
        SessionAlertService.visible = visible
        if (visible != null) context.dismissChatAlerts(visible)
        onPauseOrDispose { SessionAlertService.visible = null }
    }
}

private fun Context.syncAlertService(paired: Boolean) {
    val service = Intent(this, SessionAlertService::class.java)
    if (paired && alertsEnabled) {
        startForegroundService(service)
    } else {
        stopService(service)
        clearSessionAlerts()
    }
}

@Composable
internal fun SessionNotificationSetting() {
    val context = LocalContext.current
    var enabled by remember { mutableStateOf(context.alertsEnabled) }
    fun setEnabled(value: Boolean) {
        context.alertPreferences.edit().putBoolean(ENABLED, value).apply()
        enabled = value
        context.syncAlertService(paired = true)
    }
    LifecycleResumeEffect(Unit) {
        enabled = context.alertsEnabled
        onPauseOrDispose {}
    }
    val request = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        setEnabled(granted)
    }
    fun toggle(value: Boolean) {
        when {
            !value || context.notifications.areNotificationsEnabled() -> setEnabled(value)
            Build.VERSION.SDK_INT >= 33 && !context.alertPreferences.getBoolean("asked", false) -> {
                context.alertPreferences.edit().putBoolean("asked", true).apply()
                request.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
            else -> {
                context.alertPreferences.edit().putBoolean(ENABLED, true).apply()
                context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                    .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
            }
        }
    }

    Row(Modifier.fillMaxWidth().toggleable(enabled, role = Role.Switch, onValueChange = ::toggle)
        .padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).padding(end = 16.dp)) {
            Text("Session notifications", style = MaterialTheme.typography.bodyMedium)
            Text("Questions, approvals and finished turns. Keeps a connection to paired desktops in the background.",
                color = colors.muted, style = MaterialTheme.typography.bodySmall)
        }
        Switch(checked = enabled, onCheckedChange = null)
    }
}
