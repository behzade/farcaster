package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import android.content.ClipData
import android.util.LruCache
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.fromHtml
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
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

private data class MarkdownBlock(val content: String, val code: Boolean, val link: Color)
private val renderedBlocks = object : LruCache<MarkdownBlock, AnnotatedString>(512 * 1024) {
    override fun sizeOf(key: MarkdownBlock, value: AnnotatedString) = key.content.length + value.length

    override fun create(key: MarkdownBlock): AnnotatedString {
        val rendered = AnnotatedString.fromHtml(
            if (key.code) key.content.replace("\n", "<br />").replace(" ", "&nbsp;") else key.content.trim(),
            linkStyles = TextLinkStyles(style = SpanStyle(color = key.link)),
        )
        if (key.code) return rendered
        return rendered.subSequence(0, rendered.text.trimEnd('\n', '\r').length).withRtlFont()
    }
}

@Composable
internal fun MarkdownMessage(text: String, html: String?, tint: Color, style: TextStyle) {
    val paragraph = style.copy(textDirection = TextDirection.ContentOrLtr)
    if (html == null) {
        val display = remember(text) { AnnotatedString(text).withRtlFont() }
        Text(display, Modifier.fillMaxWidth(), color = tint, style = paragraph)
        return
    }
    val sections = remember(html) {
        val blocks = mutableListOf<Pair<String, Boolean>>()
        var start = 0
        for (match in codeBlocks.findAll(html)) {
            if (match.range.first > start) blocks.add(html.substring(start, match.range.first) to false)
            blocks.add(match.groupValues[1].trimEnd() to true)
            start = match.range.last + 1
        }
        if (start < html.length) blocks.add(html.substring(start) to false)
        blocks
    }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for ((content, code) in sections) {
            val link = colors.link
            val display = remember(content, code, link) {
                checkNotNull(renderedBlocks.get(MarkdownBlock(content, code, link)))
            }
            if (display.isEmpty()) continue
            if (code) {
                val clipboard = LocalClipboard.current
                val scope = rememberCoroutineScope()
                Row(Modifier.fillMaxWidth().background(colors.panel, RoundedCornerShape(6.dp)),
                    verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.weight(1f).horizontalScroll(rememberScrollState()).padding(10.dp)) {
                        Text(display, softWrap = false, fontFamily = lilex, fontSize = 12.sp, color = tint,
                            style = TextStyle(textDirection = TextDirection.Ltr))
                    }
                    IconButton(onClick = {
                        scope.launch {
                            val codeText = display.text.replace('\u00a0', ' ')
                            clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Code", codeText)))
                        }
                    }) { Glyph(R.drawable.fc_copy, "Copy code", size = 15.dp) }
                }
            } else {
                Text(display, Modifier.fillMaxWidth(), color = tint, style = paragraph)
            }
        }
    }
}
