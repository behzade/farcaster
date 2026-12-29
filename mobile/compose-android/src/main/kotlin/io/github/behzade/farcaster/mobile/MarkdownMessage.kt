package io.github.behzade.farcaster.mobile

import android.content.ClipData
import android.text.TextDirectionHeuristics
import android.util.LruCache
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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

private val blockTags = Regex("""<pre><code(?: [^>]*)?>([\s\S]*?)</code></pre>|</?blockquote>""")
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
        val html = if (key.code) key.content.replace(" ", "&nbsp;").replace("\n", "<br>")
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
internal class MessageSection(val blocks: List<MessageBlock>, val quoteDepth: Int = 0) {
    val quoted get() = quoteDepth > 0
}

internal fun plainMessage(text: String) =
    listOf(MessageSection(listOf(MessageBlock(AnnotatedString(text).withRtlFont()))))

internal fun TranscriptRow.renderMessage(palette: Palette): List<MessageSection> {
    val markup = html ?: return plainMessage(text)
    val inline = SpanStyle(fontFamily = lilex, fontSize = 14.sp, color = palette.code, background = palette.panel)
    return buildList {
        var depth = 0
        var blocks = mutableListOf<MessageBlock>()
        fun endSection() {
            if (blocks.isEmpty()) return
            add(MessageSection(blocks, depth))
            blocks = mutableListOf()
        }
        fun appendBlock(content: String, code: Boolean) {
            if (content.isBlank()) return
            val key = MarkdownBlock(content, code, palette.link, inline)
            val display = checkNotNull(renderedBlocks.get(key))
            if (display.isNotEmpty()) blocks.add(MessageBlock(display, code))
        }
        var start = 0
        // Android's HTML reader drops quote boundaries. Keep code with the surrounding prose.
        for (match in blockTags.findAll(markup)) {
            if (match.range.first > start) appendBlock(markup.substring(start, match.range.first), false)
            val code = match.groups[1]
            if (code != null) {
                appendBlock(code.value.trimEnd(), true)
            } else {
                endSection()
                depth += if (match.value == "<blockquote>") 1 else -1
            }
            start = match.range.last + 1
        }
        if (start < markup.length) appendBlock(markup.substring(start), false)
        endSection()
        // A label or attachment can stand alone. Files always belong to the sender.
        if (isEmpty() || (last().quoted && attachments.isNotEmpty())) add(MessageSection(emptyList()))
    }
}

@Composable
private fun quoteModifier(section: MessageSection): Modifier {
    val rtl = remember(section) {
        val text = section.blocks.first().display
        TextDirectionHeuristics.FIRSTSTRONG_LTR.isRtl(text, 0, text.length)
    }
    val indent = 12.dp * section.quoteDepth.coerceAtMost(4)
    val rule = colors.accent
    return Modifier.fillMaxWidth()
        .semantics { contentDescription = "Quote" }
        .drawBehind {
            val inset = 1.5.dp.toPx()
            val edge = (indent - 12.dp).toPx() + inset
            val x = if (rtl) size.width - edge else edge
            drawLine(rule, Offset(x, inset), Offset(x, size.height - inset), inset * 2, StrokeCap.Round)
        }
        .then(if (rtl) Modifier.absolutePadding(right = indent) else Modifier.absolutePadding(left = indent))
        .padding(vertical = 2.dp)
}

@Composable
internal fun MarkdownMessage(section: MessageSection, color: Color, wrap: Boolean, skillTokens: Set<String> = emptySet()) {
    val paragraph = MaterialTheme.typography.bodyLarge.copy(textDirection = TextDirection.ContentOrLtr)
    val width = if (wrap) Modifier else Modifier.fillMaxWidth()
    val tint = if (section.quoted) colors.muted else color
    val modifier = if (section.quoted) quoteModifier(section) else Modifier
    Column(modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (block in section.blocks) {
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
                val style = colors.skillStyle
                val styled = remember(display, skillTokens, style) { display.withSkills(skillTokens, style) }
                Text(styled, width, color = tint, style = paragraph)
            }
        }
    }
}
