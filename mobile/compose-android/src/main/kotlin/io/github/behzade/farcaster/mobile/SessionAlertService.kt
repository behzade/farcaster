package io.github.behzade.farcaster.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import io.github.behzade.farcaster.mobile.core.AlertKind
import io.github.behzade.farcaster.mobile.core.AlertUpdate
import io.github.behzade.farcaster.mobile.core.ChatAlert
import io.github.behzade.farcaster.mobile.core.Machine
import kotlinx.coroutines.*

private const val LISTENER = "alert-connection"
private const val ATTENTION = "attention"
private const val RESULTS = "turn-results"
private const val SERVICE_ID = 1
private const val ALERT_ID = 2
private const val SEEN = "seen/"
private const val MAX_RETRY_MS = 60_000L

private fun Context.seen(machine: String) = alertPreferences.getStringSet(SEEN + machine, null)

internal fun Context.dismissChatAlerts(chat: ChatKey) {
    for (tag in seen(chat.machine).orEmpty()) {
        if (tag.startsWith("${chat.machine}/${chat.id}/")) notifications.cancel(tag, ALERT_ID)
    }
}

internal fun Context.clearSessionAlerts(keep: Set<String> = emptySet()) {
    for (key in alertPreferences.all.keys.filter { it.startsWith(SEEN) }) {
        val machine = key.removePrefix(SEEN)
        if (machine in keep) continue
        for (tag in seen(machine).orEmpty()) notifications.cancel(tag, ALERT_ID)
        alertPreferences.edit().remove(key).apply()
    }
}

class SessionAlertService : Service() {
    internal companion object {
        // Both lifecycle changes and delivery run on the main thread.
        var visible: ChatKey? = null
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var reload: Job? = null
    private enum class State { Waiting, Connected, Unsupported }

    private val watchers = mutableMapOf<String, Watcher>()
    private var status = "Connecting to paired desktops…"

    override fun onBind(intent: Intent?) = null

    override fun onCreate() {
        super.onCreate()
        notifications.createNotificationChannels(listOf(
            NotificationChannel(LISTENER, "Background connection", NotificationManager.IMPORTANCE_LOW),
            NotificationChannel(ATTENTION, "Questions and approvals", NotificationManager.IMPORTANCE_HIGH),
            NotificationChannel(RESULTS, "Finished turns", NotificationManager.IMPORTANCE_DEFAULT),
        ))
        startForeground(SERVICE_ID, listenerNotification())
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!alertsEnabled) {
            stopSelf()
            return START_NOT_STICKY
        }
        reload?.cancel()
        reload = scope.launch {
            handling({ stopSelf() }) {
                val machines = application.callMobile { machines() }
                val paired = machines.mapTo(mutableSetOf(), Machine::id)
                for (id in watchers.keys - paired) watchers.remove(id)?.job?.cancel()
                clearSessionAlerts(paired)
                if (paired.isEmpty()) {
                    stopSelf()
                    return@handling
                }
                for (machine in machines) {
                    watchers.getOrPut(machine.id) { Watcher(machine) }.machine = machine
                }
                updateStatus()
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private inner class Watcher(var machine: Machine) {
        var state = State.Waiting
        val job = scope.launch {
            val id = machine.id
            var revision: ULong? = null
            var retry = 1_000L
            while (isActive && alertsEnabled) {
                var pause = 0L
                handling({
                    if (state != State.Unsupported) state = State.Waiting
                    pause = retry
                    retry = (retry * 2).coerceAtMost(MAX_RETRY_MS)
                }) {
                    val update = application.callMobile { sessionAlerts(id, revision) }
                    retry = 1_000L
                    state = if (update is AlertUpdate.Unsupported) State.Unsupported else State.Connected
                    if (state == State.Unsupported) pause = MAX_RETRY_MS
                    if (update is AlertUpdate.Changed) {
                        deliver(machine, update.items)
                        revision = update.revision
                    }
                }
                updateStatus()
                delay(pause)
            }
            if (isActive) stopSelf()
        }
    }

    private fun updateStatus() {
        val connected = watchers.values.count { it.state == State.Connected }
        val text = when {
            watchers.values.any { it.state == State.Unsupported } -> "Update Farcaster on the desktop to receive alerts"
            connected == 0 -> "Waiting for a paired desktop"
            watchers.size == 1 -> "Connected to your desktop"
            else -> "Connected to $connected of ${watchers.size} desktops"
        }
        if (status != text) {
            status = text
            notifications.notify(SERVICE_ID, listenerNotification())
        }
    }

    private fun listenerNotification(): Notification {
        val intent = Intent(this, FarcasterActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        return Notification.Builder(this, LISTENER)
            .setSmallIcon(R.drawable.fc_arrows_clockwise)
            .setContentTitle("Session notifications")
            .setContentText(status)
            .setContentIntent(PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .build()
    }

    private fun deliver(machine: Machine, items: List<ChatAlert>) {
        val previous = seen(machine.id)
        val current = mutableSetOf<String>()
        for (item in items) {
            // Desktop-only prompts never appear in the phone's conversation.
            val desktop = item.kind == AlertKind.INPUT
            val tag = if (desktop) "desktop/${machine.id}/${item.id}" else "${machine.id}/${item.session}/${item.id}"
            val chat = ChatKey(machine.id, item.session)
            if (!current.add(tag) || tag in previous.orEmpty() || (!desktop && visible == chat)) continue
            val needsInput = item.kind == AlertKind.QUESTION || desktop
            // On first use show outstanding requests, but don't replay past results.
            if (previous == null && !needsInput) continue
            val label = when (item.kind) {
                AlertKind.QUESTION -> "Question"
                AlertKind.INPUT -> "Input needed on desktop"
                AlertKind.COMPLETED -> "Turn finished"
                AlertKind.FAILED -> "Turn failed"
            }
            val icon = if (item.kind == AlertKind.COMPLETED) R.drawable.fc_check_circle else R.drawable.fc_warning_circle
            val notification = Notification.Builder(this, if (needsInput) ATTENTION else RESULTS)
                .setSmallIcon(icon)
                .setContentTitle(label)
                .setContentText(item.title.ifBlank { "Untitled session" })
                .setSubText(machine.label)
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setContentIntent(openChatIntent(chat))
                .setAutoCancel(true)
                .build()
            notifications.notify(tag, ALERT_ID, notification)
        }
        for (tag in previous.orEmpty() - current) notifications.cancel(tag, ALERT_ID)
        alertPreferences.edit().putStringSet(SEEN + machine.id, current).apply()
    }
}
