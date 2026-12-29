package io.github.behzade.farcaster.mobile

import android.app.ForegroundServiceStartNotAllowedException
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat
import io.github.behzade.farcaster.mobile.core.AlertUpdate
import io.github.behzade.farcaster.mobile.core.ChatAlert
import io.github.behzade.farcaster.mobile.core.Machine
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.merge

private const val LISTENER = "alert-connection"
private const val ATTENTION = "attention"
private const val RESULTS = "turn-results"
private const val SERVICE_ID = 1
private const val ALERT_ID = 2
private const val SEEN = "seen/"
private const val MAX_RETRY_MS = 5 * 60_000L

private fun Context.seen(machine: String) = alertPreferences.getStringSet(SEEN + machine, null)

private fun Context.cancelAlert(tag: String) {
    SessionBanners.dismiss(tag)
    notifications.cancel(tag, ALERT_ID)
}

internal fun Context.dismissChatAlerts(chat: ChatKey) {
    val prefix = chat.alertPrefix
    for (tag in seen(chat.machine).orEmpty()) {
        if (tag.startsWith(prefix)) cancelAlert(tag)
    }
}

internal fun Context.clearSessionAlerts(keep: Set<String> = emptySet()) {
    for (key in alertPreferences.all.keys.filter { it.startsWith(SEEN) }) {
        val machine = key.removePrefix(SEEN)
        if (machine in keep) continue
        for (tag in seen(machine).orEmpty()) cancelAlert(tag)
        alertPreferences.edit().remove(key).apply()
    }
}

internal class AlertRetries(private val id: String, private val networks: Flow<ULong?>) {
    companion object {
        private val signals = MutableSharedFlow<String?>()
        suspend fun wake(machine: String? = null) = signals.emit(machine)
    }

    private var network: ULong? = null
    private var pauseMs = 0L

    suspend fun awaitNetwork() {
        if (pauseMs > 0) withTimeoutOrNull(pauseMs) {
            // Comparing generations also catches a change during the failed request.
            merge(networks.filter { it != network }, signals.filter { it == null || it == id }).first()
        }
        val current = networks.filterNotNull().first()
        // App resume gets one attempt. Only a new network or a reply resets backoff.
        if (current != network) pauseMs = 0
        network = current
    }

    fun failed() {
        pauseMs = (pauseMs * 2).coerceIn(1_000L, MAX_RETRY_MS)
    }

    fun updateRequired() {
        pauseMs = MAX_RETRY_MS
    }

    fun received() {
        pauseMs = 0
    }
}

// The app can lose foreground access between requesting and starting the service.
// Keep alerts enabled and let the next resume try again.
internal inline fun tryStartAlertService(start: () -> Unit) = try {
    start()
    true
} catch (error: IllegalStateException) {
    if (Build.VERSION.SDK_INT < 31 || error !is ForegroundServiceStartNotAllowedException) throw error
    false
}

class SessionAlertService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var reload: Job? = null
    private var foreground = false
    private val watchers = mutableMapOf<String, Watcher>()

    override fun onBind(intent: Intent?) = null

    override fun onCreate() {
        super.onCreate()
        notifications.createNotificationChannels(listOf(
            NotificationChannel(LISTENER, "Background connection", NotificationManager.IMPORTANCE_LOW)
                .apply { setShowBadge(false) },
            NotificationChannel(ATTENTION, "Questions and approvals", NotificationManager.IMPORTANCE_HIGH),
            NotificationChannel(RESULTS, "Finished turns", NotificationManager.IMPORTANCE_DEFAULT),
        ))
        foreground = tryStartAlertService { startForeground(SERVICE_ID, listenerNotification()) }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (!foreground || !alertsEnabled) {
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
                AlertRetries.wake()
                for (machine in machines) {
                    watchers.getOrPut(machine.id) { Watcher(machine) }.machine = machine
                }
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private inner class Watcher(var machine: Machine) {
        val job = scope.launch {
            val id = machine.id
            val retries = AlertRetries(id, application.onlineNetworks)
            var revision: ULong? = null
            while (isActive) {
                retries.awaitNetwork()
                if (!alertsEnabled) break
                handling({ retries.failed() }, onUpdateRequired = { retries.updateRequired() }) {
                    val update = application.callMobile { sessionAlerts(id, revision) }
                    if (update is AlertUpdate.Changed) {
                        deliver(machine, update.items)
                        revision = update.revision
                    }
                    retries.received()
                }
            }
            if (isActive) stopSelf()
        }
    }

    // Post once per service lifetime. Reconnecting must never bring back a dismissed notice.
    private fun listenerNotification(): Notification {
        val intent = Intent(this, FarcasterActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        return NotificationCompat.Builder(this, LISTENER)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("Session alerts are on")
            .setContentIntent(PendingIntent.getActivity(this, 0, intent, PendingIntent.FLAG_IMMUTABLE))
            .setCategory(Notification.CATEGORY_SERVICE)
            .setVisibility(Notification.VISIBILITY_SECRET)
            .setSilent(true)
            .setLocalOnly(true)
            .setShowWhen(false)
            .build()
    }

    private fun deliver(machine: Machine, items: List<ChatAlert>) {
        val previous = seen(machine.id)
        val current = mutableSetOf<String>()
        for (item in items) {
            val notice = SessionNotice(machine, item)
            if (!current.add(notice.tag) || notice.tag in previous.orEmpty()) continue
            // On first use show outstanding requests, but don't replay past results.
            if (previous == null && !notice.needsInput) continue
            if (!SessionBanners.deliverInApp(notice)) post(notice)
        }
        for (tag in previous.orEmpty() - current) cancelAlert(tag)
        if (previous != current) alertPreferences.edit().putStringSet(SEEN + machine.id, current).apply()
    }

    private fun post(notice: SessionNotice) {
        val notification = Notification.Builder(this, if (notice.needsInput) ATTENTION else RESULTS)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(notice.title)
            .setContentText(notice.body)
            .setStyle(Notification.BigTextStyle().bigText(notice.body))
            .setSubText(notice.source)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setContentIntent(openChatIntent(notice.target))
            .setAutoCancel(true)
            .build()
        notifications.notify(notice.tag, ALERT_ID, notification)
    }
}
