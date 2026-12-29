package io.github.behzade.farcaster.mobile

import android.graphics.Color.parseColor
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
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
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.toSize

internal val themeFiles = linkedMapOf(
    "Farcaster" to "farcaster.css",
    "Everforest Dark" to "everforest-dark.css",
    "Everforest Light" to "everforest-light.css",
    "Rosé Pine" to "rose-pine.css",
    "Rosé Pine Dawn" to "rose-pine-dawn.css",
)

internal fun themeName(name: String?): String = themeFiles.entries.firstOrNull {
    it.key.equals(name, true) || it.value.removeSuffix(".css").equals(name, true)
}?.key ?: "Farcaster"

internal class Palette(values: Map<String, Color>, val light: Boolean) {
    val canvas = values.getValue("canvas")
    val panel = values.getValue("panel")
    val composer = values.getValue("composer")
    val surface = values.getValue("surface")
    val highlight = values.getValue("highlight")
    val border = values.getValue("border")
    val focusBorder = values.getValue("focus_border")
    val text = values.getValue("text")
    val muted = values.getValue("muted")
    val subtle = values.getValue("subtle")
    val accent = values.getValue("accent")
    val panelSelection = if (highlight == panel) accent.copy(alpha = 0.12f).compositeOver(panel) else highlight
    val link = values.getValue("link")
    val code = values.getValue("code")
    val skill = values.getValue("skill")
    val skillStyle = SpanStyle(color = skill, fontWeight = FontWeight.SemiBold)
    val file = values.getValue("file")
    val error = values.getValue("error")
    val warning = values.getValue("warning")
    val indicator = values.getValue("indicator")
    val success = values.getValue("success")
}

private val LocalPalette = staticCompositionLocalOf<Palette> { error("Farcaster theme required") }
internal val colors: Palette
    @Composable get() = LocalPalette.current

internal val screenInset = 16.dp
internal val windowSize: DpSize
    @Composable get() = with(LocalDensity.current) { LocalWindowInfo.current.containerSize.toSize().toDpSize() }

private val sourceSans = FontFamily(
    Font(R.font.source_sans_regular), Font(R.font.source_sans_it, style = FontStyle.Italic),
    Font(R.font.source_sans_medium, FontWeight.Medium),
    Font(R.font.source_sans_mediumit, FontWeight.Medium, FontStyle.Italic),
    Font(R.font.source_sans_semibold, FontWeight.SemiBold),
    Font(R.font.source_sans_semiboldit, FontWeight.SemiBold, FontStyle.Italic),
    Font(R.font.source_sans_bold, FontWeight.Bold),
    Font(R.font.source_sans_boldit, FontWeight.Bold, FontStyle.Italic),
)
internal val lilex = FontFamily(Font(R.font.lilex_regular))
internal val vazirmatn = FontFamily(
    Font(R.font.vazirmatn_regular), Font(R.font.vazirmatn_medium, FontWeight.Medium),
    Font(R.font.vazirmatn_semibold, FontWeight.SemiBold), Font(R.font.vazirmatn_bold, FontWeight.Bold),
)

private val reading = TextStyle(fontFamily = sourceSans, fontSize = 16.sp, lineHeight = 24.sp)
private val body = reading.copy(fontSize = 14.sp, lineHeight = 19.sp)
private val caption = reading.copy(fontSize = 13.sp, lineHeight = 18.sp)
private val heading = reading.copy(fontSize = 20.sp, lineHeight = 26.sp, fontWeight = FontWeight.SemiBold)
private val typography = Typography(
    bodyLarge = reading, bodyMedium = body, bodySmall = caption,
    labelLarge = body.copy(fontWeight = FontWeight.SemiBold),
    labelMedium = caption, labelSmall = caption,
    titleLarge = heading, headlineSmall = heading,
    titleMedium = reading.copy(fontWeight = FontWeight.SemiBold),
    titleSmall = body.copy(fontWeight = FontWeight.SemiBold),
)

@Composable
internal fun FarcasterTheme(name: String, content: @Composable () -> Unit) {
    val context = LocalContext.current
    val file = themeFiles.getValue(themeName(name))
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
        secondary = appearance.accent, onSecondary = appearance.canvas,
        secondaryContainer = appearance.highlight, onSecondaryContainer = appearance.text,
        background = appearance.canvas, onBackground = appearance.text,
        surface = appearance.panel, onSurface = appearance.text,
        surfaceVariant = appearance.surface, onSurfaceVariant = appearance.muted,
        surfaceContainer = appearance.surface, surfaceContainerHigh = appearance.surface,
        surfaceContainerHighest = appearance.highlight, surfaceTint = Color.Transparent,
        outline = appearance.border, outlineVariant = appearance.border.copy(alpha = 0.55f),
        error = appearance.error,
    )
    MaterialTheme(
        colorScheme = schemeWithPalette,
        typography = typography,
        shapes = Shapes(
            extraSmall = RoundedCornerShape(6.dp), small = RoundedCornerShape(6.dp),
            medium = RoundedCornerShape(8.dp), large = RoundedCornerShape(10.dp),
            extraLarge = RoundedCornerShape(16.dp),
        ),
    ) { CompositionLocalProvider(LocalPalette provides appearance, content = content) }
}

@Composable
internal fun Glyph(id: Int, label: String? = null, size: Dp = 18.dp, tint: Color = colors.muted) {
    Icon(painterResource(id), label, Modifier.size(size), tint)
}

@Composable
internal fun Problem(text: String?, modifier: Modifier = Modifier) {
    if (text != null) Text(text, modifier, style = MaterialTheme.typography.bodyMedium, color = colors.error)
}
