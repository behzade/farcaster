package io.github.behzade.farcaster.mobile

import io.github.behzade.farcaster.mobile.core.QuestionItem
import io.github.behzade.farcaster.mobile.core.Questions
import org.junit.Assert.*
import org.junit.Test

class QuestionFormsTest {
    private val forms = QuestionForms()
    private val optional = Questions("optional", listOf(
        QuestionItem("one", "", "First", emptyList(), true, false),
        QuestionItem("two", "", "Second", emptyList(), true, false),
    ))
    private val permission = optional.copy(id = "permission")
    private val current get() = checkNotNull(forms.current)

    private fun startDraft(): QuestionForm {
        forms.update(optional)
        current.values["one"] = "answer"
        current.index = 1
        return current
    }

    @Test fun draftSurvivesPhoneAndDesktopPermissions() {
        startDraft().values["two"] = "still typing"
        forms.update(permission)
        assertTrue(current.values.isEmpty())
        forms.markAnswered(current)
        forms.update(permission.copy())
        assertNull(forms.current)
        forms.update(null, desktopOnly = true)
        forms.update(optional.copy())
        assertEquals(1, current.index)
        assertEquals(mapOf("one" to "answer", "two" to "still typing"), current.values)
    }

    @Test fun lateAnswerClearsOnlyTheSubmittedDraft() {
        val submitted = startDraft()
        forms.update(permission)
        forms.markAnswered(submitted)
        assertEquals(permission, current.request)
        forms.update(optional)
        assertTrue(current.values.isEmpty())
    }

    @Test fun changedOrClearedRequestsCannotReuseOldAnswers() {
        startDraft()
        val changed = optional.copy(items = optional.items.drop(1))
        forms.update(changed)
        assertTrue(current.values.isEmpty())
        current.values["two"] = "new answer"
        forms.update(null, desktopOnly = true)
        forms.update(null)
        forms.update(changed)
        assertTrue(current.values.isEmpty())
    }
}
