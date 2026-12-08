package io.github.behzade.farcaster.mobile

import android.graphics.Color.parseColor
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

internal val themeFiles = linkedMapOf(
    "Farcaster" to "farcaster.css",
    "Everforest Dark" to "everforest-dark.css",
    "Everforest Light" to "everforest-light.css",
    "Rosé Pine" to "rose-pine.css",
    "Rosé Pine Dawn" to "rose-pine-dawn.css",
)

internal class Palette(private val values: Map<String, Color>, val light: Boolean) {
    val canvas = values.getValue("canvas")
    val panel = values.getValue("panel")
    val composer = values.getValue("composer")
    val surface = values.getValue("surface")
    val highlight = values.getValue("highlight")
    val border = values.getValue("border")
    val text = values.getValue("text")
    val muted = values.getValue("muted")
    val subtle = values.getValue("subtle")
    val accent = values.getValue("accent")
    val link = values.getValue("link")
    val code = values.getValue("code")
    val file = values.getValue("file")
    val error = values.getValue("error")
    val warning = values.getValue("warning")
    val indicator = values.getValue("indicator")
    val success = values.getValue("success")
}

private val palette = staticCompositionLocalOf<Palette> { error("Farcaster theme required") }
internal val colors: Palette
    @Composable get() = palette.current

internal val plex = FontFamily(
    Font(R.font.plex_regular), Font(R.font.plex_medium, FontWeight.Medium),
    Font(R.font.plex_semibold, FontWeight.SemiBold),
)
internal val lilex = FontFamily(Font(R.font.lilex_regular))
internal val vazirmatn = FontFamily(
    Font(R.font.vazirmatn_regular), Font(R.font.vazirmatn_medium, FontWeight.Medium),
    Font(R.font.vazirmatn_semibold, FontWeight.SemiBold), Font(R.font.vazirmatn_bold, FontWeight.Bold),
)

@Composable
internal fun FarcasterTheme(name: String, content: @Composable () -> Unit) {
    val context = LocalContext.current
    val file = themeFiles.entries.firstOrNull {
        it.key.equals(name, true) || it.value.removeSuffix(".css").equals(name, true)
    }?.value ?: "farcaster.css"
    val appearance = remember(context, file) {
        val css = context.assets.open(file).bufferedReader().use { it.readText() }
        val fields = Regex("""--([a-z_]+):\s*(#[\da-fA-F]{6});""").findAll(css)
            .associate { it.groupValues[1] to Color(parseColor(it.groupValues[2])) }
        Palette(fields, css.contains("""data-appearance="light""""))
    }
    val scheme = if (appearance.light) lightColorScheme() else darkColorScheme()
    val schemeWithPalette = scheme.copy(
        primary = appearance.accent, onPrimary = appearance.canvas,
        primaryContainer = appearance.highlight, onPrimaryContainer = appearance.text,
        background = appearance.canvas, onBackground = appearance.text,
        surface = appearance.panel, onSurface = appearance.text,
        surfaceVariant = appearance.surface, onSurfaceVariant = appearance.muted,
        surfaceContainer = appearance.surface, surfaceContainerHigh = appearance.highlight,
        outline = appearance.border, outlineVariant = appearance.highlight, error = appearance.error,
    )
    val body = TextStyle(fontFamily = plex, fontSize = 15.sp, lineHeight = 24.sp)
    MaterialTheme(
        colorScheme = schemeWithPalette,
        typography = Typography(
            bodyLarge = body, bodyMedium = body.copy(fontSize = 13.sp, lineHeight = 20.sp),
            bodySmall = body.copy(fontSize = 12.sp, lineHeight = 18.sp),
            labelLarge = body.copy(fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold),
            labelMedium = body.copy(fontSize = 12.sp, lineHeight = 18.sp),
            titleLarge = body.copy(fontSize = 18.sp, fontWeight = FontWeight.SemiBold),
            titleMedium = body.copy(fontWeight = FontWeight.SemiBold),
        ),
    ) { CompositionLocalProvider(palette provides appearance, content = content) }
}

@Composable
internal fun Glyph(id: Int, label: String? = null, size: Dp = 18.dp, tint: Color = colors.muted) {
    Icon(painterResource(id), label, Modifier.size(size), tint)
}

@Composable
internal fun Problem(text: String?, modifier: Modifier = Modifier) {
    if (text != null) Text(text, modifier, style = MaterialTheme.typography.bodyMedium, color = colors.error)
}
