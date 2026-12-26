package io.github.behzade.farcaster.mobile

import androidx.compose.runtime.*
import io.github.behzade.farcaster.mobile.core.Questions

internal class QuestionForm(val request: Questions) {
    val values = mutableStateMapOf<String, String>()
    var index by mutableIntStateOf(0)
    var sending by mutableStateOf(false)
    var failure by mutableStateOf<String?>(null)
}

internal class QuestionForms {
    private val interrupted = mutableMapOf<String, QuestionForm>()
    private var answered: Questions? = null
    var current by mutableStateOf<QuestionForm?>(null)
        private set

    fun update(request: Questions?, desktopOnly: Boolean = false) {
        // A desktop-only permission can temporarily hide the entire form.
        if (request == null && !desktopOnly) return clear()
        if (request != null && request == answered) return
        answered = null
        if (request == current?.request) return
        current?.takeIf { it.values.isNotEmpty() }?.let { interrupted[it.request.id] = it }
        current = request?.let { next ->
            interrupted.remove(next.id)?.takeIf { it.request == next } ?: QuestionForm(next)
        }
    }

    fun markAnswered(form: QuestionForm) {
        interrupted.remove(form.request.id, form)
        if (current === form) {
            answered = form.request
            current = null
        }
    }

    fun clear() {
        current = null
        interrupted.clear()
        answered = null
    }
}
