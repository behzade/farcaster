package io.github.behzade.farcaster.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.Appearance
import io.github.behzade.farcaster.mobile.core.Machine
import io.github.behzade.farcaster.mobile.core.MobileClient
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun FarcasterSheet(
    title: String,
    preferredHeight: Dp,
    dismiss: () -> Unit,
    canDismiss: Boolean = true,
    content: @Composable ColumnScope.() -> Unit,
) {
    val dismissAllowed = rememberUpdatedState(canDismiss)
    ModalBottomSheet(
        onDismissRequest = { if (dismissAllowed.value) dismiss() },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true) {
            it != SheetValue.Hidden || dismissAllowed.value
        },
        containerColor = colors.panel,
        contentColor = colors.text,
    ) {
        BackHandler(enabled = !canDismiss) {}
        if (canDismiss) SessionBanner()
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            Column(
                Modifier.fillMaxWidth().heightIn(max = minOf(preferredHeight, maxHeight * 0.9f))
                    .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal))
                    .padding(horizontal = screenInset).padding(bottom = screenInset),
            ) {
                Text(
                    title,
                    Modifier.heightIn(min = 48.dp).wrapContentHeight(Alignment.CenterVertically),
                    style = MaterialTheme.typography.titleLarge,
                )
                content()
            }
        }
    }
}

@Composable
internal fun SettingsSheet(
    model: ChatModel,
    machines: List<Machine>,
    settings: Appearance?,
    initial: Sheet,
    dismiss: () -> Unit,
    changed: (Appearance) -> Unit,
    paired: (Machine) -> Unit,
    reconnected: (Machine) -> Unit,
    machinesChanged: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var tab by rememberSaveable { mutableStateOf(initial) }
    var problem by remember { mutableStateOf<String?>(null) }

    fun change(update: MobileClient.() -> Unit) {
        problem = null
        scope.launch {
            handling({ problem = it }) {
                changed(model.local { update(); appearance() })
            }
        }
    }

    FarcasterSheet("Settings", 600.dp, dismiss) {
        Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            for ((page, label) in listOf(Sheet.Connection to "Connection", Sheet.Appearance to "Appearance")) {
                val activeTab = tab == page
                Box(
                    Modifier.weight(1f).clip(MaterialTheme.shapes.small)
                        .then(if (activeTab) Modifier.background(colors.panelSelection) else Modifier)
                        .selectable(selected = activeTab, role = Role.Tab) { tab = page }
                        .heightIn(min = 44.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(label, color = if (activeTab) colors.text else colors.muted,
                        style = if (activeTab) MaterialTheme.typography.labelLarge else MaterialTheme.typography.bodyMedium)
                }
            }
        }
        if (tab == Sheet.Connection) {
            DeviceSettings(model, machines, settings, changed, paired, reconnected, machinesChanged)
        } else Column(
            Modifier.fillMaxWidth().weight(1f, fill = false).verticalScroll(rememberScrollState()).imePadding().padding(top = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Problem(problem)
            val currentTheme = themeName(settings?.theme)
            Column(Modifier.fillMaxWidth().selectableGroup()) {
                Text("Theme", Modifier.padding(vertical = 8.dp), color = colors.muted,
                    style = MaterialTheme.typography.labelLarge)
                for (theme in themeFiles.keys) {
                    val chosen = theme == currentTheme
                    Row(
                        Modifier.fillMaxWidth().selectable(selected = chosen, role = Role.RadioButton) {
                            change { setTheme(theme) }
                        }.heightIn(min = 48.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(theme, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                        if (chosen) Glyph(R.drawable.fc_check, tint = colors.accent)
                    }
                }
            }
            HorizontalDivider()
            val grouped = settings?.groupByProject == true
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(grouped, role = Role.Switch) { enabled ->
                    change { setGrouping(enabled) }
                },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("Group sessions by project", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                Switch(checked = grouped, onCheckedChange = null)
            }
        }
    }
}
