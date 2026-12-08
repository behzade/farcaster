package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage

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
    toolbar: @Composable ColumnScope.() -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    val rtl by remember(text) { derivedStateOf { containsRtlText(text.text) } }
    val body = MaterialTheme.typography.bodyLarge
    val shape = RoundedCornerShape(10.dp)
    Column(
        modifier.fillMaxWidth().shadow(8.dp, shape).clip(shape).background(colors.composer)
            .then(if (focused) Modifier.border(1.dp, colors.border.copy(alpha = 0.6f), shape) else Modifier)
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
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
            modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp).padding(horizontal = 10.dp)
                .onFocusChanged { focused = it.hasFocus }.then(receiver)
                .semantics { contentDescription = "Message" },
            decorator = { field ->
                Box(contentAlignment = Alignment.CenterStart) {
                    if (text.text.isEmpty()) Text("Message", color = colors.subtle, lineHeight = 22.sp)
                    field()
                }
            },
        )
        if (attachment != null) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                if (attachmentImage != null) {
                    AsyncImage(attachmentImage, null, Modifier.size(width = 76.dp, height = 56.dp))
                } else Glyph(R.drawable.fc_paperclip, size = 14.dp)
                Text(attachment, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, color = colors.muted)
                IconButton(enabled = canRemoveAttachment, onClick = removeAttachment) {
                    Glyph(R.drawable.fc_x, "Remove attachment")
                }
            }
        }
        toolbar()
    }
}

@Composable
internal fun ComposerAttachButton(enabled: Boolean, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(44.dp)) {
        Glyph(R.drawable.fc_paperclip, "Attach file")
    }
}

@Composable
internal fun ComposerSendButton(enabled: Boolean, opening: Boolean = false, onClick: () -> Unit) {
    IconButton(onClick = onClick, enabled = enabled, modifier = Modifier.size(44.dp)) {
        if (opening) {
            CircularProgressIndicator(
                Modifier.size(18.dp).semantics { contentDescription = "Opening chat" },
                strokeWidth = 2.dp,
            )
        } else {
            Glyph(R.drawable.fc_arrow_up, "Send", 18.dp, if (enabled) colors.text else colors.subtle)
        }
    }
}

@Composable
internal fun <T> RowScope.ComposerMenu(
    label: String,
    description: String,
    options: List<T>,
    display: (T) -> String,
    enabled: Boolean,
    modifier: Modifier = Modifier.weight(1f, fill = false),
    choose: (T) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Box(modifier) {
        Row(
            Modifier.heightIn(min = 44.dp).clip(RoundedCornerShape(7.dp))
                .semantics { contentDescription = description }
                .clickable(enabled = enabled, role = Role.Button) { expanded = true }.padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(label, Modifier.weight(1f, fill = false), color = colors.muted, maxLines = 1,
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
