package io.github.behzade.farcaster.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import io.github.behzade.farcaster.mobile.core.ChangedFile
import io.github.behzade.farcaster.mobile.core.FileDiff
import kotlinx.coroutines.launch

private fun ChangedFile.rowKey() = key.joinToString(",")

@Composable
internal fun CheckoutScreen(model: ChatModel, chat: ChatKey, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    var branch by remember { mutableStateOf("") }
    var count by remember { mutableStateOf<UInt?>(null) }
    var files by remember { mutableStateOf(emptyList<ChangedFile>()) }
    var next by remember { mutableStateOf<UInt?>(null) }
    var current by remember { mutableStateOf<ChangedFile?>(null) }
    var diff by remember(current) { mutableStateOf<FileDiff?>(null) }
    var failure by remember(current) { mutableStateOf<String?>(null) }
    var loading by remember { mutableStateOf(false) }
    var retry by remember { mutableIntStateOf(0) }

    suspend fun read(offset: UInt) {
        loading = true
        failure = null
        try {
            handling({ failure = it }) {
                val page = model.call { checkoutFiles(chat.machine, chat.id, offset) }
                branch = page.branch
                count = page.count
                files = (if (offset == 0u) page.files else files + page.files).distinctBy(ChangedFile::rowKey)
                next = page.nextOffset
            }
        } finally { loading = false }
    }

    LaunchedEffect(chat, retry) { read(0u) }
    LaunchedEffect(current, retry) {
        val file = current ?: return@LaunchedEffect
        failure = null
        handling({ failure = it }) { diff = model.call { checkoutDiff(chat.machine, chat.id, file.key) } }
    }

    fun back() {
        if (current != null) current = null else close()
    }
    Dialog(
        onDismissRequest = ::back,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        BackHandler(onBack = ::back)
        SessionBanner()
        Surface(Modifier.fillMaxSize(), color = colors.canvas, contentColor = colors.text) {
            Column(
                Modifier.fillMaxSize().navigationBarsPadding()
                    .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal)),
            ) {
                Row(
                    Modifier.fillMaxWidth().statusBarsPadding().heightIn(min = 48.dp).padding(end = screenInset),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    IconButton(onClick = ::back) { Glyph(R.drawable.fc_arrow_left, "Back") }
                    Column(Modifier.weight(1f).padding(vertical = 8.dp, horizontal = 4.dp)) {
                        Text(current?.path ?: "Changes", style = MaterialTheme.typography.titleMedium,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val detail = listOfNotNull(branch.takeIf(String::isNotBlank), current?.status).joinToString(" · ")
                        if (detail.isNotEmpty()) Row(
                            horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Glyph(R.drawable.fc_git_branch, size = 14.dp)
                            Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.muted,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                    }
                    val total = count
                    if (current == null && total != null) Text(if (total == 1u) "1 file" else "$total files",
                        color = colors.muted, style = MaterialTheme.typography.bodyMedium)
                }
                HorizontalDivider(Modifier.padding(horizontal = screenInset))
                Problem(failure, Modifier.padding(horizontal = screenInset))
                if (failure != null) TextButton(onClick = { retry++ }) { Text("Retry") }
                val patch = diff
                if (current == null) {
                    if (loading) LinearProgressIndicator(Modifier.fillMaxWidth())
                    LazyColumn(Modifier.weight(1f)) {
                        if (count == 0u) item { Text("Working tree is clean", Modifier.padding(screenInset), color = colors.muted) }
                        items(files, key = ChangedFile::rowKey) { file ->
                            Row(
                                Modifier.fillMaxWidth().clickable { current = file }.heightIn(min = 48.dp)
                                    .padding(horizontal = screenInset, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                val kind = file.status.substringBefore(" · ")
                                val layer = file.status.substringAfter(" · ", "")
                                Column(Modifier.weight(1f)) {
                                    Text(file.path, style = MaterialTheme.typography.bodyMedium)
                                    if (layer.isNotBlank()) Text(layer, color = colors.subtle,
                                        style = MaterialTheme.typography.bodySmall)
                                }
                                val tint = when (kind) {
                                    "A", "?" -> colors.success
                                    "D" -> colors.error
                                    "M" -> colors.warning
                                    else -> colors.muted
                                }
                                Text(kind, color = tint, style = MaterialTheme.typography.labelMedium, fontFamily = lilex)
                            }
                        }
                        val offset = next
                        if (offset != null) item {
                            TextButton(enabled = !loading, onClick = { scope.launch { read(offset) } }) { Text("More files") }
                        }
                    }
                } else if (patch != null) {
                    if (patch.truncated) Text("Diff truncated", Modifier.padding(screenInset), color = colors.muted)
                    if (patch.patch.isBlank()) Text("No text changes", Modifier.padding(screenInset), color = colors.muted)
                    else {
                        val lines = remember(patch.patch) { patch.patch.split('\n') }
                        SelectionContainer(Modifier.weight(1f)) {
                            LazyColumn(Modifier.horizontalScroll(rememberScrollState())) {
                                items(lines.size) { index ->
                                    val line = lines[index]
                                    val tint = when {
                                        line.startsWith("+++") || line.startsWith("---") || line.startsWith("@@") -> colors.muted
                                        line.startsWith("+") -> colors.success
                                        line.startsWith("-") -> colors.error
                                        else -> colors.text
                                    }
                                    Text(line, Modifier.padding(horizontal = screenInset), color = tint,
                                        fontFamily = lilex, style = MaterialTheme.typography.bodySmall, softWrap = false)
                                }
                            }
                        }
                    }
                } else if (failure == null) LinearProgressIndicator(Modifier.fillMaxWidth())
            }
        }
    }
}
