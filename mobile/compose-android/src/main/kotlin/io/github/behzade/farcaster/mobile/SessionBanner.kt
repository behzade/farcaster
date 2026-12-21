package io.github.behzade.farcaster.mobile

import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalAccessibilityManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupPositionProvider
import androidx.compose.ui.window.PopupProperties
import io.github.behzade.farcaster.mobile.core.AlertKind
import kotlinx.coroutines.delay

private const val BANNER_TIMEOUT_MS = 6_000L

// Service delivery and activity lifecycle callbacks both run on the main thread.
internal object SessionBanners {
    private var resumed by mutableStateOf(false)
    private var visible: ChatKey? = null
    private val pending = mutableStateListOf<SessionNotice>()
    val current get() = if (resumed) pending.firstOrNull() else null

    fun resume(chat: ChatKey?) {
        visible = chat
        resumed = true
    }

    fun pause() {
        resumed = false
    }

    fun deliverInApp(notice: SessionNotice): Boolean {
        if (!resumed) return false
        // Desktop-only prompts never appear in the phone's conversation.
        if (notice.desktopOnly || notice.chat != visible) pending.add(notice)
        return true
    }

    fun dismiss(tag: String) {
        pending.removeAll { it.tag == tag }
    }
}

// A sheet and the checkout dialog have their own windows. Keep the banner above
// the focused window without taking focus from a text field or its keyboard.
private object BannerPosition : PopupPositionProvider {
    override fun calculatePosition(
        anchorBounds: IntRect, windowSize: IntSize, layoutDirection: LayoutDirection, popupContentSize: IntSize,
    ) = IntOffset((windowSize.width - popupContentSize.width) / 2, 0)
}

@Composable
internal fun SessionBanner() {
    val notice = SessionBanners.current ?: return
    if (!LocalWindowInfo.current.isWindowFocused) return
    val activity = LocalActivity.current as? FarcasterActivity ?: return
    val accessibility = LocalAccessibilityManager.current
    fun dismiss() = SessionBanners.dismiss(notice.tag)
    LaunchedEffect(notice.tag) {
        delay(accessibility?.calculateRecommendedTimeoutMillis(
            BANNER_TIMEOUT_MS, containsIcons = true, containsText = true, containsControls = true,
        ) ?: BANNER_TIMEOUT_MS)
        dismiss()
    }
    Popup(
        popupPositionProvider = BannerPosition,
        properties = PopupProperties(focusable = false, dismissOnClickOutside = false),
    ) {
        Surface(
            onClick = { dismiss(); activity.alertChat = notice.chat },
            modifier = Modifier.widthIn(max = 480.dp).fillMaxWidth()
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                .padding(horizontal = screenInset, vertical = 8.dp)
                .semantics { liveRegion = LiveRegionMode.Polite },
            shape = MaterialTheme.shapes.medium,
            color = colors.panel,
            contentColor = colors.text,
            border = BorderStroke(1.dp, colors.border),
            shadowElevation = 6.dp,
        ) {
            Row(Modifier.padding(start = 14.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                when (notice.kind) {
                    AlertKind.COMPLETED -> Glyph(R.drawable.fc_check_circle, tint = colors.success)
                    AlertKind.FAILED -> Glyph(R.drawable.fc_x_circle, tint = colors.error)
                    else -> Glyph(R.drawable.fc_warning_circle, tint = colors.warning)
                }
                Column(Modifier.weight(1f).padding(10.dp)) {
                    Text("${notice.label} · ${notice.source}", style = MaterialTheme.typography.bodySmall,
                        color = colors.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(notice.title, style = MaterialTheme.typography.titleMedium,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                IconButton(onClick = ::dismiss) { Glyph(R.drawable.fc_x, "Dismiss") }
            }
        }
    }
}
