package io.github.behzade.farcaster.mobile

import android.content.Context
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.edit
import coil3.compose.AsyncImage
import io.github.behzade.farcaster.mobile.core.AttachmentChange
import io.github.behzade.farcaster.mobile.core.AttachmentDetails
import io.github.behzade.farcaster.mobile.core.ModelOption

@Composable
internal fun ComposerBox(
    text: TextFieldState,
    skills: SkillCatalog?,
    editable: Boolean,
    readOnly: Boolean,
    voice: VoiceRecorder,
    file: AttachmentDetails?,
    canChangeAttachment: Boolean,
    changeAttachment: (AttachmentChange) -> Unit,
    modifier: Modifier = Modifier,
    receiver: Modifier = Modifier,
    scrollableParent: Boolean = false,
    toolbar: @Composable ColumnScope.(focused: Boolean) -> Unit,
) {
    var focused by remember(voice.meter) { mutableStateOf(false) }
    val rtl by remember(text) { derivedStateOf { containsRtlText(text.text) } }
    val body = MaterialTheme.typography.bodyLarge
    val shape = MaterialTheme.shapes.large
    val besideText = file != null && windowSize.width >= 640.dp
    val requester = remember { FocusRequester() }
    val query by remember(text) { derivedStateOf { skillQuery(text.text, text.selection) } }
    var picker by remember(text, skills, voice.meter) { mutableStateOf<SkillQuery?>(null) }
    var dismissed by remember(skills, query, focused) { mutableStateOf(false) }
    val canChoose = editable && !readOnly && voice.meter == null && skills != null
    val skillStyle = colors.skillStyle
    val highlight = remember(skills, skillStyle) { skills?.highlight(skillStyle) }

    @Composable
    fun AttachmentPreview(modifier: Modifier) {
        if (file == null) return
        Row(
            modifier.padding(start = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (file.image != null) {
                AsyncImage(file.image, "Attached image", Modifier.size(width = 64.dp, height = 48.dp))
            } else Glyph(R.drawable.fc_paperclip, size = 14.dp)
            Text(file.name, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                color = colors.muted, style = MaterialTheme.typography.bodyMedium)
            file.inline?.let { inline ->
                TextButton(
                    enabled = canChangeAttachment,
                    onClick = { changeAttachment(AttachmentChange.ToggleInline) },
                    modifier = Modifier.semantics {
                        contentDescription = if (inline) "Send as a file reference" else "Send contents inline"
                    },
                    contentPadding = PaddingValues(horizontal = 6.dp),
                ) { Text(if (inline) "Inline" else "Link", maxLines = 1) }
            }
            IconButton(enabled = canChangeAttachment, onClick = { changeAttachment(AttachmentChange.Remove) }) {
                Glyph(R.drawable.fc_x, "Remove attachment")
            }
        }
    }

    Column(
        modifier.fillMaxWidth().shadow(2.dp, shape).clip(shape).background(colors.composer)
            .then(if (focused) Modifier.border(1.dp, colors.focusBorder.copy(alpha = 0.6f), shape) else Modifier)
            .padding(4.dp),
    ) {
        // In a chat, reserve space for actions first, even with a landscape keyboard.
        val fieldModifier = Modifier.fillMaxWidth()
            .then(if (scrollableParent) Modifier else Modifier.weight(1f, fill = false))
        if (canChoose && !dismissed) {
            val active = picker ?: query?.takeIf { focused }
            if (active != null) SkillMenu(text, skills, active) {
                picker = null
                dismissed = true
            }
        }
        if (voice.meter != null) {
            Row(fieldModifier, verticalAlignment = Alignment.CenterVertically) {
                RecordingStrip(voice.meter, voice.dictation, Modifier.weight(1f))
                if (besideText) AttachmentPreview(Modifier.widthIn(max = 292.dp))
            }
        } else BasicTextField(
            state = text,
            enabled = editable,
            readOnly = readOnly,
            outputTransformation = highlight,
            lineLimits = TextFieldLineLimits.MultiLine(maxHeightInLines = 6),
            cursorBrush = SolidColor(colors.accent),
            textStyle = body.copy(
                color = colors.text, lineHeight = 22.sp,
                textDirection = TextDirection.ContentOrLtr,
                fontFamily = if (rtl) vazirmatn else body.fontFamily,
            ),
            modifier = fieldModifier.focusRequester(requester).onFocusChanged { focused = it.hasFocus }.then(receiver)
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
                    if (besideText) AttachmentPreview(Modifier.widthIn(max = 292.dp))
                    if (canChoose) {
                        IconButton(
                            onClick = {
                                requester.requestFocus()
                                picker = if (query == null) text.skillPicker() else null
                                dismissed = false
                            },
                            modifier = Modifier.size(44.dp).semantics { contentDescription = "Insert skill" },
                        ) {
                            Text("$", fontFamily = lilex, color = colors.skill, fontSize = 18.sp)
                        }
                    }
                }
            },
        )
        if (!besideText) AttachmentPreview(Modifier)
        toolbar(focused)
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
private fun RecordingStrip(meter: RecordingMeter, dictation: Boolean, modifier: Modifier) {
    val tint = colors.muted
    Row(
        modifier.heightIn(min = 44.dp).padding(horizontal = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(8.dp).background(colors.error, CircleShape))
        Text(if (dictation) "Dictating" else "Recording", style = MaterialTheme.typography.bodyMedium)
        Text(meter.duration, color = tint, style = MaterialTheme.typography.bodyMedium)
        Canvas(Modifier.weight(1f).height(24.dp)) {
            val levels = meter.levels
            val step = maxOf(5.dp.toPx(), size.width / levels.size)
            val stroke = 2.dp.toPx()
            val bars = minOf(levels.size, (size.width / step).toInt())
            for (i in 0 until bars) {
                val x = size.width - (i + 0.5f) * step
                val half = 0.5.dp.toPx() + levels[levels.lastIndex - i] * 10.dp.toPx()
                drawLine(tint, Offset(x, center.y - half), Offset(x, center.y + half), stroke, StrokeCap.Round)
            }
        }
    }
}

internal enum class ComposerContent { EMPTY, ATTACHMENT_ONLY, TEXT }

internal fun composerContent(text: CharSequence, hasAttachment: Boolean) = when {
    text.isNotBlank() -> ComposerContent.TEXT
    hasAttachment -> ComposerContent.ATTACHMENT_ONLY
    else -> ComposerContent.EMPTY
}

@Composable
internal fun ComposerActions(
    voice: VoiceRecorder,
    content: ComposerContent,
    canSend: Boolean,
    submitting: Boolean,
    queue: (() -> Unit)? = null,
    focused: Boolean = false,
    send: () -> Unit,
) {
    val micLabel = if (voice.dictation) "Dictate message" else "Record voice message"
    when {
        voice.working || submitting -> Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
            CircularProgressIndicator(
                Modifier.size(18.dp).semantics {
                    contentDescription = when {
                        voice.working -> "Processing recording"
                        voice.dictation -> "Opening chat"
                        else -> "Saving message"
                    }
                },
                strokeWidth = 2.dp,
            )
        }
        voice.meter != null -> PrimaryButton(true, voice.finish) { tint ->
            if (voice.dictation) Glyph(R.drawable.fc_check, "Finish dictation", tint = tint)
            else Glyph(R.drawable.fc_arrow_up, "Send voice message", tint = tint)
        }
        content == ComposerContent.EMPTY -> PrimaryButton(voice.canRecord, voice.record) {
            Glyph(R.drawable.fc_microphone, micLabel, 19.dp, it)
        }
        else -> {
            if (content == ComposerContent.ATTACHMENT_ONLY && voice.canRecord) {
                IconButton(onClick = voice.record, modifier = Modifier.size(44.dp)) {
                    Glyph(R.drawable.fc_microphone, micLabel, 19.dp, colors.text)
                }
            }
            if (queue == null) {
                PrimaryButton(canSend, send) { Glyph(R.drawable.fc_arrow_up, "Send", tint = it) }
            } else {
                SteerButton(canSend, focused && content == ComposerContent.TEXT, send, queue)
            }
        }
    }
}

private const val QUEUE_HINT_SEEN = "queue_hint_seen"
private const val QUEUE_ACTION = "Queue for next turn"

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SteerButton(enabled: Boolean, typing: Boolean, steer: () -> Unit, queue: () -> Unit) {
    var menu by remember(enabled) { mutableStateOf(false) }
    val context = LocalContext.current
    val hints = remember(context) { context.getSharedPreferences("composer-hints", Context.MODE_PRIVATE) }
    val hint = rememberTooltipState()
    LaunchedEffect(enabled, typing, menu) {
        if (enabled && typing && !menu && !hints.getBoolean(QUEUE_HINT_SEEN, false)) {
            hints.edit { putBoolean(QUEUE_HINT_SEEN, true) }
            hint.show()
        }
    }
    Box {
        TooltipBox(
            positionProvider = TooltipDefaults.rememberTooltipPositionProvider(TooltipAnchorPosition.Above),
            tooltip = { PlainTooltip { Text("Tap to steer. Hold to queue.") } },
            state = hint,
            enableUserInput = false,
            focusable = false,
        ) {
            PrimaryButton(enabled, steer, onLongClick = {
                hint.dismiss()
                menu = true
            }) { Glyph(R.drawable.fc_arrow_up, "Steer message", tint = it) }
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            DropdownMenuItem(
                text = { Text(QUEUE_ACTION) },
                enabled = enabled && menu,
                onClick = {
                    if (menu) {
                        menu = false
                        queue()
                    }
                },
            )
        }
    }
}

@Composable
private fun PrimaryButton(
    enabled: Boolean,
    onClick: () -> Unit,
    onLongClick: (() -> Unit)? = null,
    icon: @Composable (Color) -> Unit,
) {
    Box(
        Modifier.size(44.dp).clip(CircleShape).combinedClickable(
            enabled = enabled,
            role = Role.Button,
            onLongClickLabel = QUEUE_ACTION.takeIf { onLongClick != null },
            onLongClick = onLongClick,
            hapticFeedbackEnabled = true,
            onClick = onClick,
        ),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(30.dp).background(if (enabled) colors.accent else colors.surface, MaterialTheme.shapes.medium),
            contentAlignment = Alignment.Center,
        ) { icon(if (enabled) colors.canvas else colors.subtle) }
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
