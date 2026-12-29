package io.github.behzade.farcaster.mobile

import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.behzade.farcaster.mobile.core.Appearance
import io.github.behzade.farcaster.mobile.core.ConnectionRoute
import io.github.behzade.farcaster.mobile.core.Machine
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

private enum class DevicePage { List, Device, Details, Pair }

private class DeviceActions(private val scope: CoroutineScope) {
    var busy by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)

    fun launch(work: suspend () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            try { handling({ error = it }, work = work) } finally { busy = false }
        }
    }
}

@Composable
internal fun ColumnScope.DeviceSettings(
    model: ChatModel,
    machines: List<Machine>,
    settings: Appearance?,
    changed: (Appearance) -> Unit,
    paired: (Machine) -> Unit,
    reconnected: (Machine) -> Unit,
    machinesChanged: () -> Unit,
) {
    var page by rememberSaveable { mutableStateOf(DevicePage.List) }
    var selected by rememberSaveable { mutableStateOf<String?>(null) }
    val machine = machines.firstOrNull { it.id == selected }
    val screen = when {
        machines.isEmpty() || page == DevicePage.Pair -> DevicePage.Pair
        machine == null -> DevicePage.List
        else -> page
    }
    fun back() {
        if (page == DevicePage.Details) page = DevicePage.Device
        else {
            selected = null
            page = DevicePage.List
        }
    }
    val nested = machines.isNotEmpty() && screen != DevicePage.List

    LaunchedEffect(machines.map(Machine::id)) {
        for (device in machines) {
            if (!model.catalogs[device.id].loading) model.catalogs.refreshCurrent(device.id)
        }
    }

    key(screen, selected) {
        BackHandler(enabled = nested, onBack = ::back)
        val scope = rememberCoroutineScope()
        val actions = remember { DeviceActions(scope) }
        val busy = actions.busy
        var rename by rememberSaveable { mutableStateOf<String?>(null) }
        var forget by remember { mutableStateOf(false) }

        Column(Modifier.fillMaxWidth().weight(1f, fill = false).verticalScroll(rememberScrollState())
            .imePadding().padding(top = 12.dp)) {
            if (machines.isNotEmpty()) {
                val title = when (screen) {
                    DevicePage.Device -> machine?.label.orEmpty()
                    DevicePage.Details -> "Connection details"
                    DevicePage.Pair -> "Pair another device"
                    DevicePage.List -> "Paired devices"
                }
                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (nested) IconButton(onClick = ::back, modifier = Modifier.size(44.dp)) {
                        Glyph(R.drawable.fc_arrow_left, "Back")
                    }
                    Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (screen == DevicePage.Device && machine != null) DeviceStatus(model, machine)
                }
                HorizontalDivider(Modifier.padding(bottom = 8.dp))
            }

            Problem(actions.error)
            when {
                screen == DevicePage.Pair -> PairDevice(model, actions) {
                    paired(it)
                    back()
                }
                screen == DevicePage.List -> {
                    for (device in machines) {
                        DeviceRow(device.label, onClick = {
                            selected = device.id
                            page = DevicePage.Device
                        }) {
                            DeviceStatus(model, device)
                            Glyph(R.drawable.fc_caret_right, size = 14.dp)
                        }
                    }
                    DeviceRow("Pair another device", color = colors.accent, onClick = { page = DevicePage.Pair }) {
                        Glyph(R.drawable.fc_plus, tint = colors.accent)
                    }
                    HorizontalDivider(Modifier.padding(vertical = 8.dp))
                    SessionNotificationSetting()
                }
                machine != null && screen == DevicePage.Device -> {
                    DeviceRow("Rename", enabled = !busy, onClick = { rename = machine.label }) { Glyph(R.drawable.fc_pencil_simple) }
                    DeviceRow(if (busy) "Reconnecting…" else "Reconnect", enabled = !busy, onClick = {
                        actions.launch { reconnected(model.call { reconnect(machine.id, null) }) }
                    }) { Glyph(R.drawable.fc_arrows_clockwise) }
                    DeviceRow("Connection details", onClick = { page = DevicePage.Details }) {
                        Glyph(R.drawable.fc_caret_right, size = 14.dp)
                    }
                    HorizontalDivider(Modifier.padding(vertical = 8.dp))
                    DeviceRow("Forget device", enabled = !busy, color = colors.error, onClick = { forget = true })
                }
                machine != null -> ConnectionDetails(model, machine, settings?.relayUrl.orEmpty(), actions, changed, reconnected)
            }
            if (!nested) {
                val name = settings?.deviceName.orEmpty()
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
                DeviceRow(if (name.isBlank()) "Name this device" else "This device",
                    enabled = !busy, onClick = { rename = name }) {
                    if (name.isNotBlank()) Text(name, Modifier.weight(1f), color = colors.muted,
                        style = MaterialTheme.typography.bodyMedium, maxLines = 1,
                        textAlign = TextAlign.End, overflow = TextOverflow.Ellipsis)
                    Glyph(R.drawable.fc_pencil_simple)
                }
            }
        }

        rename?.let { name ->
            AlertDialog(
                onDismissRequest = { rename = null },
                title = { Text(if (machine == null) "Rename this device" else "Rename device") },
                text = { PanelTextField(name, { rename = it }, "Device name") },
                confirmButton = {
                    TextButton(enabled = !busy && (machine != null || name.isNotBlank()), onClick = {
                        rename = null
                        actions.launch {
                            if (machine == null) changed(model.call { nameDevice(name); appearance() })
                            else {
                                model.local { nameMachine(machine.id, name) }
                                machinesChanged()
                            }
                        }
                    }) { Text("Save") }
                },
                dismissButton = { TextButton(onClick = { rename = null }) { Text("Cancel") } },
            )
        }

        if (forget && machine != null) {
            AlertDialog(
                onDismissRequest = { forget = false },
                title = { Text("Forget ${machine.label}?") },
                text = { Text("You’ll need to pair again to connect to this device.") },
                confirmButton = {
                    TextButton(enabled = !busy, onClick = {
                        forget = false
                        actions.launch {
                            model.call { forgetMachine(machine.id) }
                            machinesChanged()
                            back()
                        }
                    }) { Text("Forget", color = colors.error) }
                },
                dismissButton = { TextButton(onClick = { forget = false }) { Text("Cancel") } },
            )
        }
    }
}

@Composable
private fun DeviceRow(
    label: String,
    enabled: Boolean = true,
    color: Color = colors.text,
    onClick: () -> Unit,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    Row(
        Modifier.fillMaxWidth().clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .heightIn(min = 50.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium,
            maxLines = 1, overflow = TextOverflow.Ellipsis, color = color)
        trailing()
    }
}

@Composable
private fun DeviceStatus(model: ChatModel, machine: Machine) {
    val catalog = model.catalogs[machine.id]
    val route = model.routes[machine.id]
    val online = route != null && catalog.online == true
    val status = catalog.updateRequired ?: when {
        !online && catalog.loading -> "Connecting…"
        !online -> "Offline"
        route is ConnectionRoute.Direct -> "Connected · Direct"
        else -> "Connected · Relay"
    }
    Text(status, style = MaterialTheme.typography.bodySmall, color = if (online) colors.success else colors.muted)
}

@Composable
private fun PairDevice(
    model: ChatModel,
    actions: DeviceActions,
    paired: (Machine) -> Unit,
) {
    val context = LocalContext.current
    val busy = actions.busy
    var link by rememberSaveable { mutableStateOf("") }
    var code by remember { mutableStateOf<String?>(null) }
    fun join(uri: String) {
        if (busy || uri.isBlank()) return
        link = ""
        actions.launch {
            val pending = model.call { beginPairing(uri) }
            try {
                code = pending.code()
                paired(model.call { confirmPairing(pending) })
            } finally {
                code = null
                pending.close()
            }
        }
    }
    val scan = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val uri = result.data?.getStringExtra("pairing")
        if (uri != null) join(uri)
        else result.data?.getStringExtra("error")?.let { actions.error = it }
    }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("On desktop, open Settings → Connections and scan the QR code with this device.",
            color = colors.muted, style = MaterialTheme.typography.bodyMedium)
        Button(enabled = !busy, shape = MaterialTheme.shapes.small, onClick = {
            scan.launch(Intent(context, PairingScannerActivity::class.java))
        }) { Text("Scan QR code") }
        Row(verticalAlignment = Alignment.CenterVertically) {
            PanelTextField(link, { link = it }, "Or paste the pairing URL", Modifier.weight(1f), enabled = !busy)
            TextButton(enabled = !busy && link.isNotBlank(), onClick = { join(link) }) { Text("Pair device") }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        code?.let {
            Text("Confirm code on desktop", style = MaterialTheme.typography.labelLarge)
            Text(it, style = MaterialTheme.typography.titleLarge)
        }
    }
}

@Composable
private fun ConnectionDetails(
    model: ChatModel,
    machine: Machine,
    savedRelay: String,
    actions: DeviceActions,
    changed: (Appearance) -> Unit,
    reconnected: (Machine) -> Unit,
) {
    val busy = actions.busy
    var address by rememberSaveable { mutableStateOf("") }
    var relay by rememberSaveable(savedRelay) { mutableStateOf(savedRelay) }
    var shared by rememberSaveable { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(machine.label, Modifier.weight(1f), style = MaterialTheme.typography.labelLarge,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            DeviceStatus(model, machine)
        }
        val route = model.routes[machine.id]
        if (route is ConnectionRoute.Direct) {
            Text("Local address · ${route.address}", color = colors.muted, style = MaterialTheme.typography.bodyMedium)
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            PanelTextField(address, { address = it }, "Manual LAN address", Modifier.weight(1f), enabled = !busy)
            TextButton(enabled = address.isNotBlank() && !busy, onClick = {
                actions.launch {
                    reconnected(model.call { reconnect(machine.id, address) })
                    address = ""
                }
            }) { Text("Connect") }
        }
        HorizontalDivider()
        Text("Relay for all paired devices", style = MaterialTheme.typography.labelLarge)
        PanelTextField(relay, { relay = it; shared = false }, "Relay URL", Modifier.fillMaxWidth(), enabled = !busy)
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            TextButton(enabled = !busy, onClick = {
                actions.launch {
                    relay = model.call { sharedRelay(machine.id) }
                    shared = true
                }
            }) { Text("Get shared relay") }
            TextButton(enabled = !busy && (shared || relay.trim() != savedRelay), onClick = {
                actions.launch {
                    changed(model.call {
                        if (shared) useSharedRelay(machine.id, relay) else setRelayUrl(relay)
                        appearance()
                    })
                    shared = false
                    reconnected(machine)
                }
            }) { Text(if (shared) "Verify and save" else "Save relay") }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
    }
}
