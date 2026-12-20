package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

@Composable
internal fun SearchField(state: TextFieldState, label: String) {
    val style = MaterialTheme.typography.bodyMedium
    BasicTextField(
        state = state,
        modifier = Modifier.fillMaxWidth().background(colors.canvas, MaterialTheme.shapes.small)
            .semantics { contentDescription = label },
        textStyle = style.copy(color = colors.text),
        lineLimits = TextFieldLineLimits.SingleLine,
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        cursorBrush = SolidColor(colors.accent),
        decorator = { input ->
            Row(
                Modifier.heightIn(min = 44.dp).padding(start = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Glyph(R.drawable.fc_magnifying_glass, size = 16.dp)
                Box(Modifier.weight(1f).padding(horizontal = 8.dp), contentAlignment = Alignment.CenterStart) {
                    if (state.text.isEmpty()) Text(label, color = colors.muted, style = style,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    input()
                }
                if (state.text.isNotEmpty()) IconButton(
                    onClick = { state.setTextAndPlaceCursorAtEnd("") }, modifier = Modifier.size(44.dp),
                ) { Glyph(R.drawable.fc_x, "Clear search", 16.dp) }
            }
        },
    )
}

@Composable
internal fun PanelTextField(
    value: String,
    onValueChange: (String) -> Unit,
    label: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    singleLine: Boolean = true,
    visualTransformation: VisualTransformation = VisualTransformation.None,
) {
    TextField(
        value, onValueChange, modifier, enabled = enabled, singleLine = singleLine,
        label = { Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        textStyle = MaterialTheme.typography.bodyMedium,
        shape = MaterialTheme.shapes.small,
        colors = TextFieldDefaults.colors(
            focusedContainerColor = colors.canvas, unfocusedContainerColor = colors.canvas,
            disabledContainerColor = colors.canvas, focusedIndicatorColor = colors.focusBorder,
            unfocusedIndicatorColor = Color.Transparent, disabledIndicatorColor = Color.Transparent,
        ),
        visualTransformation = visualTransformation,
    )
}
