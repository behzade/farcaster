package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import io.github.behzade.farcaster.mobile.core.ModelOption

@Composable
internal fun ComposerBox(
    text: TextFieldState,
    editable: Boolean,
    readOnly: Boolean,
    receiver: Modifier,
    attachment: String?,
    attachmentImage: ByteArray?,
    canRemoveAttachment: Boolean,
    removeAttachment: () -> Unit,
    modifier: Modifier = Modifier,
    scrollableParent: Boolean = false,
    toolbar: @Composable ColumnScope.() -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    val rtl by remember(text) { derivedStateOf { containsRtlText(text.text) } }
    val body = MaterialTheme.typography.bodyLarge
    val shape = MaterialTheme.shapes.large
    val inlineAttachment = attachment != null && windowSize.width >= 560.dp

    @Composable
    fun AttachmentPreview(modifier: Modifier) {
        if (attachment == null) return
        Row(
            modifier.padding(start = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (attachmentImage != null) {
                AsyncImage(attachmentImage, null, Modifier.size(width = 76.dp, height = 56.dp))
            } else Glyph(R.drawable.fc_paperclip, size = 14.dp)
            Text(attachment, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = colors.muted, style = MaterialTheme.typography.bodyMedium)
            IconButton(enabled = canRemoveAttachment, onClick = removeAttachment) {
                Glyph(R.drawable.fc_x, "Remove attachment")
            }
        }
    }

    Column(
        modifier.fillMaxWidth().shadow(2.dp, shape).clip(shape).background(colors.composer)
            .then(if (focused) Modifier.border(1.dp, colors.focusBorder.copy(alpha = 0.6f), shape) else Modifier)
            .padding(4.dp),
    ) {
        BasicTextField(
            state = text,
            enabled = editable,
            readOnly = readOnly,
            lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = 6),
            cursorBrush = SolidColor(colors.accent),
            textStyle = body.copy(
                color = colors.text, lineHeight = 22.sp,
                textDirection = TextDirection.ContentOrLtr,
                fontFamily = if (rtl) vazirmatn else body.fontFamily,
            ),
            // In a chat, reserve space for actions first and let long drafts scroll within the field.
            modifier = Modifier.fillMaxWidth()
                .then(if (scrollableParent) Modifier else Modifier.weight(1f, fill = false))
                .onFocusChanged { focused = it.hasFocus }.then(receiver)
                .semantics { contentDescription = "Message" },
            decorator = { field ->
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Box(
                        Modifier.weight(1f).heightIn(min = 44.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        if (text.text.isEmpty()) Text("What would you like to work on?", color = colors.muted,
                            style = body, lineHeight = 22.sp)
                        field()
                    }
                    if (inlineAttachment) AttachmentPreview(Modifier.widthIn(max = 224.dp))
                }
            },
        )
        if (!inlineAttachment) AttachmentPreview(Modifier)
        toolbar()
    }
}

@Composable
internal fun ComposerToolbar(
    attachment: @Composable () -> Unit,
    choices: @Composable RowScope.() -> Unit,
    actions: @Composable RowScope.() -> Unit,
) {
    // Measure the actual labels at the user's font scale. Keep recording and send controls
    // anchored to the bottom edge even when the choices need their own line.
    Layout(
        modifier = Modifier.fillMaxWidth(),
        content = {
            Box { attachment() }
            Row(verticalAlignment = Alignment.CenterVertically, content = choices)
            Row(verticalAlignment = Alignment.CenterVertically, content = actions)
        },
    ) { (start, middle, end), constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val leading = start.measure(loose)
        val menus = middle.measure(loose)
        val trailing = end.measure(loose.copy(maxWidth = loose.maxWidth - leading.width))
        val stacked = leading.width + menus.width + trailing.width > loose.maxWidth
        val top = if (stacked) menus.height else 0
        val height = maxOf(leading.height, trailing.height, 48.dp.roundToPx(), if (stacked) 0 else menus.height)
        layout(loose.maxWidth, top + height) {
            leading.placeRelative(0, top + (height - leading.height) / 2)
            if (stacked) menus.placeRelative(minOf(8.dp.roundToPx(), loose.maxWidth - menus.width), 0)
            else menus.placeRelative(leading.width, (height - menus.height) / 2)
            trailing.placeRelative(loose.maxWidth - trailing.width, top + (height - trailing.height) / 2)
        }
    }
}

@Composable
internal fun ComposerAttachButton(enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(44.dp)) {
        Glyph(R.drawable.fc_paperclip, "Attach file", tint = if (enabled) colors.muted else colors.subtle)
    }
}

@Composable
internal fun ComposerSendButton(enabled: Boolean, opening: Boolean = false, label: String = "Send", onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(44.dp)) {
        if (opening) {
            CircularProgressIndicator(
                Modifier.size(18.dp).semantics { contentDescription = "Opening chat" },
                strokeWidth = 2.dp,
            )
        } else {
            Box(
                Modifier.size(30.dp).background(if (enabled) colors.accent else colors.surface, MaterialTheme.shapes.medium),
                contentAlignment = Alignment.Center,
            ) { Glyph(R.drawable.fc_arrow_up, label, 18.dp, if (enabled) colors.canvas else colors.subtle) }
        }
    }
}

@Composable
internal fun RowScope.ModelMenus(
    models: List<ModelOption>,
    selected: ModelOption?,
    effort: String?,
    enabled: Boolean,
    choose: (ModelOption, String?) -> Unit,
) {
    ComposerMenu(
        selected?.label ?: "Model", "Choose model", models, ModelOption::label, enabled,
        modifier = Modifier.weight(1f, fill = false),
    ) { model ->
        choose(model, if (effort in model.efforts) effort else model.efforts.firstOrNull())
    }
    if (selected != null && selected.efforts.size > 1) ComposerMenu(
        effort ?: "Default", "Choose effort", selected.efforts, { it ?: "Default" }, enabled,
    ) { choose(selected, it) }
}

@Composable
internal fun <T> ComposerMenu(
    label: String,
    description: String,
    options: List<T>,
    display: (T) -> String,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    choose: (T) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Box(modifier) {
        Row(
            Modifier.heightIn(min = 44.dp).clip(MaterialTheme.shapes.small)
                .semantics { contentDescription = description }
                .clickable(enabled = enabled && options.isNotEmpty(), role = Role.Button) { expanded = true }
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(label, Modifier.weight(1f, fill = false), color = if (enabled && options.isNotEmpty()) colors.text else colors.muted, maxLines = 1,
                overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall)
            if (options.isNotEmpty()) Glyph(R.drawable.fc_caret_down, size = 11.dp)
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            for (option in options) DropdownMenuItem(
                text = { Text(display(option)) },
                onClick = { expanded = false; choose(option) },
            )
        }
    }
}
