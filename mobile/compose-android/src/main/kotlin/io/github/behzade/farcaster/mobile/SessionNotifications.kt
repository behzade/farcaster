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
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.behzade.farcaster.mobile.core.AlertKind
import io.github.behzade.farcaster.mobile.core.ChatAlert
import io.github.behzade.farcaster.mobile.core.Machine
import kotlinx.coroutines.flow.first

private const val ENABLED = "enabled"
internal val Context.alertPreferences get() = getSharedPreferences("session-alerts", Context.MODE_PRIVATE)
internal val Context.notifications get() = getSystemService(NotificationManager::class.java)
internal val Context.alertsEnabled get() = alertPreferences.getBoolean(ENABLED, true) && notifications.areNotificationsEnabled()

internal val ChatKey.alertPrefix get() = "$machine/$id/"

internal class SessionNotice(machine: Machine, item: ChatAlert) {
    val chat = ChatKey(machine.id, item.session)
    val source = machine.label
    val title = item.title.ifBlank { "Untitled session" }
    val kind = item.kind
    val desktopOnly = kind == AlertKind.INPUT
    val needsInput = desktopOnly || kind == AlertKind.QUESTION
    val tag = if (desktopOnly) "desktop/${machine.id}/${item.id}" else chat.alertPrefix + item.id
    val label = when (kind) {
        AlertKind.QUESTION -> "Question"
        AlertKind.INPUT -> "Input needed on desktop"
        AlertKind.COMPLETED -> "Turn finished"
        AlertKind.FAILED -> "Turn failed"
    }
}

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
internal fun SessionNotifications(machines: List<Machine>?, visible: ChatKey?) {
    val context = LocalContext.current
    LifecycleResumeEffect(visible) {
        SessionBanners.resume(visible)
        if (visible != null) context.dismissChatAlerts(visible)
        onPauseOrDispose { SessionBanners.pause() }
    }
    // Queue alerts during startup, but wait for the saved devices before syncing the service.
    if (machines == null) return
    SessionBanner()
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        // Resume checks the system setting after both the prompt and a trip to Android settings.
    }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val window = LocalWindowInfo.current
    LaunchedEffect(lifecycle, window, machines) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            val paired = machines.isNotEmpty()
            // Android can resume a newly updated app behind the lock screen.
            if (paired) snapshotFlow { window.isWindowFocused }.first { it }
            val prefs = context.alertPreferences
            if (paired && Build.VERSION.SDK_INT >= 33 && !prefs.contains(ENABLED) && !prefs.getBoolean("asked", false)) {
                prefs.edit().putBoolean("asked", true).apply()
                if (!context.notifications.areNotificationsEnabled()) {
                    permission.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            }
            context.syncAlertService(paired)
        }
    }
}

private fun Context.syncAlertService(paired: Boolean) {
    val service = Intent(this, SessionAlertService::class.java)
    if (paired && alertsEnabled) {
        tryStartAlertService { startForegroundService(service) }
    } else {
        stopService(service)
        clearSessionAlerts()
    }
}

@Composable
internal fun SessionNotificationSetting() {
    val context = LocalContext.current
    var enabled by remember { mutableStateOf(context.alertsEnabled) }
    LifecycleResumeEffect(Unit) {
        enabled = context.alertsEnabled
        onPauseOrDispose {}
    }
    fun toggle(value: Boolean) {
        context.alertPreferences.edit().putBoolean(ENABLED, value).apply()
        if (value && !context.notifications.areNotificationsEnabled()) {
            context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
        } else {
            enabled = value
            context.syncAlertService(paired = true)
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
