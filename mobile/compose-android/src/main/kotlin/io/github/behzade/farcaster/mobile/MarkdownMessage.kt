package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import android.content.ClipData
import android.util.LruCache
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.fromHtml
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.behzade.farcaster.mobile.core.Row as TranscriptRow
import kotlinx.coroutines.launch

private val codeBlocks = Regex("""<pre><code(?: [^>]*)?>([\s\S]*?)</code></pre>""")
private val textLines = Regex("[^\r\n]+")

internal fun containsRtlText(text: CharSequence): Boolean = text.codePoints().anyMatch {
    val direction = Character.getDirectionality(it)
    direction == Character.DIRECTIONALITY_RIGHT_TO_LEFT ||
        direction == Character.DIRECTIONALITY_RIGHT_TO_LEFT_ARABIC
}

private fun AnnotatedString.withRtlFont(): AnnotatedString {
    if (!containsRtlText(text)) return this
    val styled = AnnotatedString.Builder(this)
    for (line in textLines.findAll(text)) {
        if (containsRtlText(line.value)) {
            styled.addStyle(SpanStyle(fontFamily = vazirmatn), line.range.first, line.range.last + 1)
        }
    }
    return styled.toAnnotatedString()
}

private data class MarkdownBlock(val content: String, val code: Boolean, val link: Color, val inlineCode: SpanStyle)
private val renderedBlocks = object : LruCache<MarkdownBlock, AnnotatedString>(512 * 1024) {
    override fun sizeOf(key: MarkdownBlock, value: AnnotatedString) = key.content.length + value.length

    override fun create(key: MarkdownBlock): AnnotatedString {
        // Android's HTML reader preserves <tt> as a monospace span but strips <code>.
        val html = if (key.code) key.content.replace("\n", "<br />").replace(" ", "&nbsp;")
            else key.content.trim().replace("<code>", "<tt>").replace("</code>", "</tt>")
        val rendered = AnnotatedString.fromHtml(html, linkStyles = TextLinkStyles(style = SpanStyle(color = key.link)))
        if (key.code) return rendered
        val body = rendered.subSequence(0, rendered.text.trimEnd('\n', '\r').length)
        val inline = body.spanStyles.filter { it.item.fontFamily == FontFamily.Monospace }
        if (inline.isEmpty()) return body.withRtlFont()
        val styled = AnnotatedString.Builder(body)
        for (span in inline) styled.addStyle(key.inlineCode, span.start, span.end)
        return styled.toAnnotatedString().withRtlFont()
    }
}

internal class MessageBlock(val display: AnnotatedString, val code: Boolean = false)

internal fun TranscriptRow.renderMessage(palette: Palette): List<MessageBlock> {
    val markup = html ?: return listOf(MessageBlock(AnnotatedString(text).withRtlFont()))
    val inline = SpanStyle(fontFamily = lilex, fontSize = 14.sp, color = palette.code, background = palette.panel)
    return buildList {
        fun appendBlock(content: String, code: Boolean) {
            val key = MarkdownBlock(content, code, palette.link, inline)
            val display = checkNotNull(renderedBlocks.get(key))
            if (display.isNotEmpty()) add(MessageBlock(display, code))
        }
        var start = 0
        for (match in codeBlocks.findAll(markup)) {
            if (match.range.first > start) appendBlock(markup.substring(start, match.range.first), false)
            appendBlock(match.groupValues[1].trimEnd(), true)
            start = match.range.last + 1
        }
        if (start < markup.length) appendBlock(markup.substring(start), false)
    }
}

@Composable
internal fun MarkdownMessage(text: String, body: List<MessageBlock>?, tint: Color, wrap: Boolean) {
    val paragraph = MaterialTheme.typography.bodyLarge.copy(textDirection = TextDirection.ContentOrLtr)
    val width = if (wrap) Modifier else Modifier.fillMaxWidth()
    if (body == null) {
        val display = remember(text) { AnnotatedString(text).withRtlFont() }
        Text(display, width, color = tint, style = paragraph)
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (block in body) {
            val display = block.display
            if (block.code) {
                val clipboard = LocalClipboard.current
                val scope = rememberCoroutineScope()
                Row(Modifier.fillMaxWidth().background(colors.panel, MaterialTheme.shapes.small),
                    verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.weight(1f).horizontalScroll(rememberScrollState()).padding(10.dp)) {
                        Text(display, softWrap = false, fontFamily = lilex, color = tint,
                            style = MaterialTheme.typography.bodySmall.copy(textDirection = TextDirection.Ltr))
                    }
                    IconButton(onClick = {
                        scope.launch {
                            val codeText = display.text.replace('\u00a0', ' ')
                            clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Code", codeText)))
                        }
                    }) { Glyph(R.drawable.fc_copy, "Copy code", size = 15.dp) }
                }
            } else {
                Text(display, width, color = tint, style = paragraph)
            }
        }
    }
}
