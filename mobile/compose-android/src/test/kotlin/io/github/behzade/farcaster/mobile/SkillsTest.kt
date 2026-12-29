package io.github.behzade.farcaster.mobile

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import io.github.behzade.farcaster.mobile.core.SkillChoice
import org.junit.Assert.*
import org.junit.Test

class SkillsTest {
    private val review = SkillChoice("code-review", "skill:code-review", "Review code")
    private val collision = SkillChoice("skill:commit", "skill:commit", null)
    private val choices = listOf(review, collision)

    private fun query(input: String, cursor: Int = input.length) = skillQuery(input, TextRange(cursor))

    @Test fun onlyStandaloneTokensAndLeadingCommandsTriggerSuggestions() {
        for (input in listOf("cost \$100", "mail\$code", "\\\$code", "see /skill:code", "\$review.", "/usr/bin", "/tmp", "/review")) {
            assertNull(input, query(input))
        }
        assertNull(skillQuery("\$code", TextRange(1, 5)))
        assertEquals(choices, query("سلام\n$")!!.matches(choices))
        val exact = SkillChoice("cdrv", "skill:cdrv", null)
        assertEquals(listOf(exact, review), query("\$CDRV")!!.matches(choices + exact))
        assertEquals(listOf(review), query("/skill:rev")!!.matches(choices))
        assertTrue(query("\$unknown")!!.matches(choices).isEmpty())
    }

    @Test fun completionPreservesSurroundingTextAndMovesPastTheSeparator() {
        val input = "🎯 بررسی \$codex later"
        val cursor = input.indexOf("ex")
        val field = TextFieldState(input, TextRange(cursor))
        field.insertSkill(query(input, cursor)!!, review)
        assertEquals("🎯 بررسی \$code-review later", field.text.toString())
        assertEquals("later", field.text.substring(field.selection.start))
    }

    @Test fun qualifiedNamesAndCommandOnlySkillsKeepTheirSyntax() {
        val command = SkillChoice(null, "skill:check", null)
        fun complete(input: String, skill: SkillChoice, cursor: Int = input.length): String {
            val field = TextFieldState(input, TextRange(cursor))
            field.insertSkill(query(input, cursor) ?: field.skillPicker(), skill)
            return field.text.toString()
        }
        assertEquals("\$skill:commit ", complete("\$com", collision))
        assertEquals("/skill:code-review ", complete("/skill:rev", review))
        assertEquals("\$skill:code-review ", complete("\$skill:code", review))
        assertEquals("\$code-review, now", complete("\$co, now", review, 3))
        assertEquals("a \$code-review b", complete("ab", review, 1))
        for (text in listOf("please \$ch look", "\$ch please look", "please look")) {
            val cursor = if ('$' in text) text.indexOf("ch") + 2 else text.length
            assertEquals("/skill:check please look", complete(text, command, cursor))
        }
    }

    @Test fun pickerOnlyEditsTheDraftAndTokenItOpenedOn() {
        val text = TextFieldState("hello", TextRange(0, 5))
        val initial = text.skillPicker()
        text.edit {
            replace(0, 5, "world")
            selection = TextRange(0, 5)
        }
        text.insertSkill(initial, review)
        assertEquals("world", text.text.toString())
        text.insertSkill(text.skillPicker(), review)
        assertEquals("\$code-review ", text.text.toString())
        assertEquals(TextRange(13), text.selection)

        val typed = TextFieldState("\$cost", TextRange(3))
        typed.insertSkill(query("\$code", 3)!!, review)
        assertEquals("\$cost", typed.text.toString())
        typed.insertSkill(query("\$cost", 3)!!, review)
        assertEquals("\$code-review ", typed.text.toString())
    }

    @Test fun highlightsOnlyExactKnownTokensWithoutPunctuation() {
        val text = "/skill:code-review please \$code-review, \$skill:commit! \$unknown \$commit \$100 word\$code-review /skill:commit"
        val catalog = SkillCatalog(choices) { error("unexpected load") }
        val styled = AnnotatedString(text).withSkills(catalog.tokens, SpanStyle())
        val highlights = styled.spanStyles.map { text.substring(it.start, it.end) }
        assertEquals(listOf("/skill:code-review", "\$code-review", "\$skill:commit"), highlights)
        assertEquals(
            setOf("\$skill:commit"),
            referencedSkills("Use \$skill:commit, not `\$code-review` or \\\$code-review", catalog.tokens),
        )
    }
}
