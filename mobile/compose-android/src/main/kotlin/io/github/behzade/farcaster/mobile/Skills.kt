package io.github.behzade.farcaster.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.input.OutputTransformation
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Popup
import androidx.compose.ui.window.PopupProperties
import io.github.behzade.farcaster.mobile.core.SkillChoice
import kotlinx.coroutines.delay

private val SkillChoice.qualified get() = "\$skill:" + command.removePrefix("skill:")

internal class SkillCatalog(
    initial: List<SkillChoice>?,
    private val load: suspend () -> List<SkillChoice>,
) {
    var choices by mutableStateOf(initial)
        private set
    val tokens by derivedStateOf {
        buildSet {
            for (skill in choices.orEmpty()) {
                add("/" + skill.command)
                skill.alias?.let {
                    add("$" + it)
                    add(skill.qualified)
                }
            }
        }
    }

    suspend fun refresh() { choices = load() }

    fun highlight(style: SpanStyle) = OutputTransformation {
        forEachSkill(asCharSequence(), tokens) { start, end -> addStyle(style, start, end) }
    }
}

internal data class SkillQuery(val range: TextRange, val sigil: Char?, val name: String, val original: String) {
    val manual get() = sigil == null

    fun token(skill: SkillChoice) = when {
        sigil == '/' || skill.alias == null -> "/" + skill.command
        name.startsWith("skill:") -> skill.qualified
        else -> "$" + skill.alias
    }
}

private fun Char.skillCharacter() = isLetterOrDigit() || this in ":_-"

internal fun skillQuery(text: CharSequence, selection: TextRange): SkillQuery? {
    if (!selection.collapsed || selection.start !in 0..text.length) return null
    val cursor = selection.start
    var start = cursor
    while (start > 0 && text[start - 1].skillCharacter()) start--
    if (start == 0) return null
    val sigil = text[--start]
    when (sigil) {
        '$' -> if (start > 0 && !text[start - 1].isWhitespace()) return null
        '/' -> if (start != 0) return null
        else -> return null
    }
    var end = cursor
    while (end < text.length && text[end].skillCharacter()) end++
    val name = text.substring(start + 1, cursor)
    if (name.firstOrNull()?.isDigit() == true && name.all(Char::isDigit)) return null
    if (sigil == '/' && !("skill:".startsWith(name) || name.startsWith("skill:"))) return null
    return SkillQuery(TextRange(start, end), sigil, name, text.substring(start, end))
}

internal fun TextFieldState.skillPicker() = SkillQuery(selection, null, "", text.toString())

internal fun TextFieldState.insertSkill(query: SkillQuery, skill: SkillChoice) {
    // Don't overwrite a draft or token that changed while the menu was open.
    val current = if (query.manual) skillPicker() else skillQuery(text, selection)
    if (current != query) return

    val start = query.range.min
    val end = query.range.max
    val next = text.getOrNull(end)
    val token = query.token(skill)
    edit {
        if (skill.alias == null) {
            // Command-only skills must precede the request, even when picked mid-draft.
            val before = asCharSequence().substring(0, start)
            val request = if (next == ' ') before.removeSuffix(" ") else before
            val replacement = "$token $request"
            val consumeSpace = request.isEmpty() && next == ' '
            replace(0, if (consumeSpace) end + 1 else end, replacement)
            selection = TextRange(replacement.length)
        } else {
            val prefix = if (start > 0 && !asCharSequence()[start - 1].isWhitespace()) " " else ""
            val suffix = if (next != null && (next.isWhitespace() || next in ".,;:!?")) "" else " "
            val replacement = prefix + token + suffix
            replace(start, end, replacement)
            selection = TextRange(start + replacement.length + if (next == ' ') 1 else 0)
        }
    }
}

internal fun SkillQuery.matches(choices: List<SkillChoice>): List<SkillChoice> {
    if (name.isEmpty()) return choices
    // Preserve catalog order within each rank.
    val ranked = List(4) { mutableListOf<SkillChoice>() }
    for (skill in choices) {
        val value = token(skill).drop(1)
        val bare = value.removePrefix("skill:")
        val rank = when {
            value.equals(name, true) || bare.equals(name, true) -> 0
            value.startsWith(name, true) || bare.startsWith(name, true) -> 1
            value.contains(name, true) -> 2
            value.containsInOrder(name) -> 3
            else -> continue
        }
        ranked[rank].add(skill)
    }
    return ranked.flatten()
}

private fun String.containsInOrder(query: String): Boolean {
    var next = 0
    for (character in query) {
        val index = indexOf(character, next, ignoreCase = true)
        if (index < 0) return false
        next = index + 1
    }
    return true
}

private val candidates = Regex("""(?<!\S)[$/][^\s]+""")

private inline fun forEachSkill(text: CharSequence, tokens: Set<String>, highlight: (Int, Int) -> Unit) {
    if (tokens.isEmpty()) return
    for (match in candidates.findAll(text)) {
        val token = match.value.trimEnd('.', ',', ';', ':', '!', '?')
        val start = match.range.first
        if ((start == 0 || token.startsWith('$')) && token in tokens) highlight(start, start + token.length)
    }
}

internal fun AnnotatedString.withSkills(tokens: Set<String>, style: SpanStyle): AnnotatedString {
    if (tokens.isEmpty()) return this
    val builder = AnnotatedString.Builder(this)
    forEachSkill(text, tokens) { start, end -> builder.addStyle(style, start, end) }
    return builder.toAnnotatedString()
}

// Markdown removes escape characters and code delimiters. Only the original
// message can establish that a token was actually entered as a skill.
internal fun referencedSkills(source: String, tokens: Set<String>): Set<String> = buildSet {
    forEachSkill(source, tokens) { start, end -> add(source.substring(start, end)) }
}

@Composable
internal fun SkillMenu(
    text: TextFieldState,
    catalog: SkillCatalog,
    query: SkillQuery,
    dismiss: () -> Unit,
) {
    val search = remember(catalog, query.manual) { TextFieldState() }
    val filter = if (query.manual) query.copy(name = search.text.toString()) else query
    var error by remember(catalog) { mutableStateOf<String?>(null) }
    var retry by remember(catalog) { mutableIntStateOf(0) }
    var loading by remember(catalog) { mutableStateOf(false) }
    LaunchedEffect(catalog, retry) {
        if (catalog.choices != null && retry == 0) return@LaunchedEffect
        // Avoid starting a catalog process when typing a price or a path.
        if (!query.manual && retry == 0) delay(200)
        error = null
        loading = true
        handling({ error = it }) { catalog.refresh() }
        loading = false
    }

    val choices = catalog.choices
    val matches = remember(choices, filter) { filter.matches(choices.orEmpty()) }
    if (!query.manual && choices != null && query.name.isNotEmpty() && matches.isEmpty() && error == null) return

    SkillPopup(query.manual, dismiss) {
        Row(Modifier.fillMaxWidth().padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            val label = error ?: when {
                choices == null -> "Loading skills…"
                choices.isEmpty() -> "No skills available"
                query.manual -> null
                else -> "Skills"
            }
            if (label == null) {
                Box(Modifier.weight(1f)) { SearchField(search, "Search skills") }
            } else {
                Text(label, Modifier.weight(1f), color = colors.muted, style = MaterialTheme.typography.labelLarge,
                    maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            when {
                loading && choices != null -> CircularProgressIndicator(Modifier.size(20.dp))
                error != null -> TextButton(onClick = { retry++ }) { Text("Retry") }
                choices != null -> IconButton(onClick = { retry++ }) { Glyph(R.drawable.fc_repeat, "Refresh skills", 16.dp) }
            }
            IconButton(onClick = dismiss) { Glyph(R.drawable.fc_x, "Close skills", 16.dp) }
        }
        if (query.manual && !choices.isNullOrEmpty() && matches.isEmpty()) {
            Text("No matching skills", Modifier.padding(14.dp), color = colors.muted)
        }
        key(filter.name) {
            LazyColumn {
                items(matches) { skill ->
                    Column(
                        Modifier.fillMaxWidth().clickable(role = Role.Button) {
                            text.insertSkill(query, skill)
                            dismiss()
                        }.heightIn(min = 48.dp).padding(horizontal = 14.dp, vertical = 6.dp),
                        verticalArrangement = Arrangement.Center,
                    ) {
                        Text(query.token(skill), color = colors.skill, style = MaterialTheme.typography.titleSmall)
                        skill.description?.takeIf { it.isNotBlank() }?.let {
                            Text(it, color = colors.muted, style = MaterialTheme.typography.bodySmall,
                                maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SkillPopup(manual: Boolean, dismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    BackHandler(onBack = dismiss)
    var top by remember { mutableFloatStateOf(0f) }
    val height = with(LocalDensity.current) { (top.toDp() - 8.dp).coerceIn(112.dp, 244.dp) }
    Box(Modifier.fillMaxWidth().onGloballyPositioned { top = it.positionInWindow().y }) {
        Popup(
            alignment = Alignment.BottomStart,
            onDismissRequest = dismiss,
            properties = PopupProperties(focusable = manual),
        ) {
            Surface(
                modifier = Modifier.fillMaxWidth().padding(horizontal = screenInset, vertical = 4.dp),
                color = colors.panel, shape = MaterialTheme.shapes.large, shadowElevation = 6.dp,
            ) {
                Column(Modifier.heightIn(max = height), content = content)
            }
        }
    }
}
