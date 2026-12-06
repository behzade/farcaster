package io.github.behzade.farcaster.mobile

import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.Appearance
import io.github.behzade.farcaster.mobile.core.Machine
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun FarcasterSheet(
    title: String,
    height: Dp,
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
        // Material measures the 48 dp drag handle outside this content.
        Column(Modifier.fillMaxWidth().height(height - 48.dp).padding(horizontal = 16.dp).padding(bottom = 16.dp)) {
            Text(
                title,
                Modifier.heightIn(min = 48.dp).wrapContentHeight(Alignment.CenterVertically),
                style = MaterialTheme.typography.titleLarge,
            )
            content()
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SettingsSheet(
    model: ChatModel,
    machines: List<Machine>,
    active: Machine?,
    settings: Appearance?,
    initial: Sheet,
    dismiss: () -> Unit,
    changed: (Appearance) -> Unit,
    paired: (Machine) -> Unit,
    reconnected: (Machine) -> Unit,
    machinesChanged: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var tab by rememberSaveable { mutableStateOf(initial) }
    var selected by rememberSaveable { mutableStateOf(active?.id ?: machines.firstOrNull()?.id) }
    val machine = machines.firstOrNull { it.id == selected } ?: machines.firstOrNull()
    var name by rememberSaveable(settings?.deviceName) { mutableStateOf(settings?.deviceName.orEmpty()) }
    var relay by rememberSaveable(settings?.relayUrl) { mutableStateOf(settings?.relayUrl.orEmpty()) }
    var sharedRelay by rememberSaveable(machine?.id) { mutableStateOf<String?>(null) }
    var relayBusy by remember { mutableStateOf(false) }
    var alias by rememberSaveable(machine?.id, machine?.label) { mutableStateOf(machine?.label.orEmpty()) }
    var address by rememberSaveable(machine?.id) { mutableStateOf("") }
    var link by rememberSaveable { mutableStateOf("") }
    var code by remember { mutableStateOf<String?>(null) }
    var pairing by remember { mutableStateOf(false) }
    var connecting by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    var status by remember { mutableStateOf<String?>(null) }
    var forget by remember { mutableStateOf(false) }

    fun change(work: suspend () -> Unit) {
        problem = null
        scope.launch { handling({ problem = it }, work) }
    }

    fun join(uri: String) {
        if (pairing || uri.isBlank()) return
        link = ""
        pairing = true
        change {
            try {
                val pending = model.call { beginPairing(uri) }
                try {
                    code = pending.code()
                    val peer = model.call { confirmPairing(pending) }
                    selected = peer.id
                    paired(peer)
                } finally { pending.close() }
            } finally {
                code = null
                pairing = false
            }
        }
    }

    fun connect(target: Machine, route: String?) {
        if (connecting) return
        connecting = true
        status = null
        change {
            try {
                val result = model.call { reconnect(target.id, route) }
                status = "Connected to ${result.label}"
                reconnected(result)
            } finally { connecting = false }
        }
    }

    val scan = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val uri = result.data?.getStringExtra("pairing")
        if (uri != null) join(uri)
        else problem = result.data?.getStringExtra("error")
    }

    FarcasterSheet("Settings", 600.dp, dismiss) {
        PrimaryTabRow(selectedTabIndex = if (tab == Sheet.Connection) 0 else 1, containerColor = colors.panel) {
            Tab(selected = tab == Sheet.Connection, onClick = { tab = Sheet.Connection }, text = { Text("Connection") })
            Tab(selected = tab == Sheet.Appearance, onClick = { tab = Sheet.Appearance }, text = { Text("Appearance") })
        }
        Column(
            Modifier.fillMaxWidth().weight(1f, fill = false).verticalScroll(rememberScrollState()).imePadding().padding(top = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Problem(problem)
            if (tab == Sheet.Appearance) {
                val currentTheme = themeFiles.entries.firstOrNull {
                    it.key.equals(settings?.theme, true) || it.value.removeSuffix(".css").equals(settings?.theme, true)
                }?.key ?: "Farcaster"
                Text("Theme", style = MaterialTheme.typography.labelLarge)
                for (theme in themeFiles.keys) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        val choose = {
                            change { changed(model.call { setTheme(theme); appearance() }) }
                        }
                        RadioButton(selected = theme == currentTheme, onClick = choose)
                        TextButton(onClick = choose) { Text(theme) }
                    }
                }
                HorizontalDivider()
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text("Group sessions by project", Modifier.weight(1f))
                    Switch(
                        checked = settings?.groupByProject == true,
                        onCheckedChange = { enabled ->
                            change { changed(model.call { setGrouping(enabled); appearance() }) }
                        },
                    )
                }
            } else {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Glyph(R.drawable.fc_globe, tint = if (machine == null) colors.subtle else colors.success)
                    Text(
                        when {
                            code != null -> "Awaiting approval"
                            pairing || connecting -> "Connecting…"
                            machine == null -> "Not connected"
                            else -> status ?: "Device paired"
                        },
                        Modifier.weight(1f), style = MaterialTheme.typography.labelLarge,
                    )
                    if (machine != null) TextButton(onClick = { forget = true }) { Text("Forget") }
                }
                if (machines.size > 1) ChoiceMenu("Machine", machine?.label.orEmpty(), machines, Machine::label) {
                    if (sharedRelay != null && it.id != machine?.id) {
                        relay = settings?.relayUrl.orEmpty()
                        sharedRelay = null
                    }
                    selected = it.id
                    status = null
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    OutlinedTextField(name, { name = it }, Modifier.weight(1f), singleLine = true,
                        label = { Text("This device’s name") })
                    TextButton(onClick = { change { changed(model.call { nameDevice(name); appearance() }) } }) { Text("Save") }
                }
                if (machine != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        OutlinedTextField(alias, { alias = it }, Modifier.weight(1f), singleLine = true,
                            label = { Text("Paired machine name") })
                        TextButton(onClick = { change { model.call { nameMachine(machine.id, alias) }; machinesChanged() } }) {
                            Text("Save")
                        }
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        OutlinedTextField(address, { address = it }, Modifier.weight(1f), singleLine = true,
                            label = { Text("LAN address for ${machine.label}") })
                        TextButton(enabled = address.isNotBlank() && !connecting, onClick = { connect(machine, address) }) { Text("Connect") }
                    }
                    for (route in machine.addresses) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(route.address, Modifier.weight(1f))
                            Switch(
                                checked = route.enabled,
                                enabled = !connecting,
                                modifier = Modifier.semantics { contentDescription = "Use ${route.address}" },
                                onCheckedChange = { enabled ->
                                    change {
                                        model.call { setAddressEnabled(machine.id, route.address, enabled) }
                                        status = null
                                        machinesChanged()
                                    }
                                },
                            )
                        }
                    }
                    TextButton(enabled = !connecting, onClick = { connect(machine, null) }) { Text("Find machine") }
                    HorizontalDivider()
                }
                OutlinedTextField(
                    relay, { relay = it; sharedRelay = null }, Modifier.fillMaxWidth(), singleLine = true,
                    enabled = !relayBusy,
                    label = { Text("Relay URL") },
                    supportingText = { Text("Use the same URL on your paired devices.") },
                )
                if (machine != null) {
                    TextButton(enabled = !relayBusy, onClick = {
                        relayBusy = true
                        change {
                            try {
                                val url = model.call { this.sharedRelay(machine.id) }
                                if (selected == machine.id || selected == null) {
                                    relay = url
                                    sharedRelay = url
                                }
                            } finally {
                                relayBusy = false
                            }
                        }
                    }) { Text("Get shared relay") }
                }
                val offer = sharedRelay?.takeIf { it == relay && machine != null }
                TextButton(enabled = !relayBusy && (offer != null || relay.trim() != settings?.relayUrl.orEmpty()), onClick = {
                    relayBusy = true
                    change {
                        try {
                            changed(model.call {
                                if (offer != null && machine != null) useSharedRelay(machine.id, offer)
                                else setRelayUrl(relay)
                                appearance()
                            })
                            sharedRelay = null
                            model.wakeOutbox()
                            if (machine != null) {
                                model.catalogs.refresh(machine.id, "")
                                reconnected(machine)
                            }
                        } finally {
                            relayBusy = false
                        }
                    }
                }) { Text(if (offer != null) "Verify and save relay" else "Save relay") }
                HorizontalDivider()
                Text("Scan the QR code in Farcaster Desktop → Settings → Connections to pair over your network.",
                    color = colors.muted, style = MaterialTheme.typography.bodyMedium)
                Button(enabled = !pairing, onClick = {
                    handlingScanner(context, { problem = it }) {
                        scan.launch(Intent(context, PairingScannerActivity::class.java))
                    }
                }) { Text("Scan QR code") }
                OutlinedTextField(link, { link = it }, Modifier.fillMaxWidth(), enabled = !pairing, singleLine = true,
                    label = { Text("Or paste the pairing URL") })
                TextButton(enabled = !pairing && link.isNotBlank(), onClick = { join(link) }) { Text("Pair device") }
                if (pairing) LinearProgressIndicator(Modifier.fillMaxWidth())
                code?.let { Text("Confirm code on desktop", style = MaterialTheme.typography.labelLarge); Text(it) }
            }
        }
    }

    if (forget && machine != null) {
        AlertDialog(
            onDismissRequest = { forget = false },
            title = { Text("Forget this paired machine?") },
            confirmButton = {
                TextButton(onClick = {
                    forget = false
                    change { model.call { forgetMachine(machine.id) }; machinesChanged() }
                }) { Text("Forget") }
            },
            dismissButton = { TextButton(onClick = { forget = false }) { Text("Cancel") } },
        )
    }
}

private fun handlingScanner(context: android.content.Context, onError: (String) -> Unit, launch: () -> Unit) {
    try {
        System.loadLibrary("farcaster_mobile_core")
        launch()
    } catch (error: LinkageError) {
        onError(error.message ?: context.getString(android.R.string.unknownName))
    }
}

@Composable
internal fun <T> ChoiceMenu(
    label: String, selected: String, options: List<T>, display: (T) -> String, choose: (T) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        OutlinedButton(onClick = { expanded = true }, enabled = options.isNotEmpty()) {
            Text(if (selected.isBlank()) label else "$label · $selected", Modifier.weight(1f, fill = false))
            Spacer(Modifier.width(6.dp))
            Glyph(R.drawable.fc_caret_down, size = 14.dp)
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            for (option in options) DropdownMenuItem(
                text = { Text(display(option)) },
                onClick = { expanded = false; choose(option) },
            )
        }
    }
}
