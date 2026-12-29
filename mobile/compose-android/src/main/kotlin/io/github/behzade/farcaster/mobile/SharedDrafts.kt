package io.github.behzade.farcaster.mobile

import android.content.Context
import kotlinx.coroutines.sync.withLock
import io.github.behzade.farcaster.mobile.core.SharedComposerDraft
import java.security.MessageDigest

internal class SharedDrafts(context: Context) {
    // Store only the revision and hash. The existing composer store owns the actual draft.
    private val bases = context.getSharedPreferences("shared-composer-bases", Context.MODE_PRIVATE)
    private fun key(chat: ChatKey) = "${chat.machine}/${chat.id}"
    private fun hash(text: String) = android.util.Base64.encodeToString(
        MessageDigest.getInstance("SHA-256").digest(text.toByteArray()), android.util.Base64.NO_WRAP,
    )

    private fun remember(chat: ChatKey, draft: SharedComposerDraft) {
        bases.edit().putString(key(chat), "${draft.revision}:${hash(draft.text)}").apply()
    }

    fun pending() = bases.all.keys.filter { it.startsWith("pending:") }.mapNotNull {
        val key = it.removePrefix("pending:")
        key.substringAfterLast('/').toLongOrNull()?.let { id -> ChatKey(key.substringBeforeLast('/'), id) }
    }

    fun markPending(chat: ChatKey) {
        bases.edit().putBoolean("pending:" + key(chat), true).apply()
    }

    fun known(chat: ChatKey) = bases.contains(key(chat)) || bases.contains("pending:" + key(chat))

    fun forget(machine: String) {
        val edit = bases.edit()
        bases.all.keys.filter { it.removePrefix("pending:").startsWith("$machine/") }.forEach { edit.remove(it) }
        edit.apply()
    }

    fun staged(chat: ChatKey, sent: String) {
        markPending(chat)
        val base = bases.getString(key(chat), null) ?: return
        if (base.substringAfter(':') != hash(sent)) bases.edit().remove(key(chat)).apply()
    }

    suspend fun resolve(chat: ChatKey, editor: Editor, desktop: SharedComposerDraft, useDesktop: Boolean, model: ChatModel) {
        editor.syncLock.withLock {
            if (editor.staging || !editor.sharedDrafts || editor.conflictingDraft != desktop) return
            val previous = editor.text.text.toString()
            if (useDesktop && !model.applySharedDraft(chat, editor, previous, desktop.text)) return
            remember(chat, desktop)
            markPending(chat)
            editor.conflictingDraft = null
        }
        model.syncDraft(chat, editor)
    }

    suspend fun sync(chat: ChatKey, editor: Editor, model: ChatModel) {
        if (editor.staging || !editor.syncLock.tryLock()) return
        try {
            val text = editor.text.text.toString()
            if (text.toByteArray().size > 32 * 1024) return
            val base = bases.getString(key(chat), null)
            val dirty = base != null && base.substringAfter(':') != hash(text)
            val edit = if (dirty) SharedComposerDraft(base!!.substringBefore(':'), text) else null
            var wrote = edit != null
            val submission = editor.sharedSubmission
            var host = model.call { syncComposerText(chat.machine, chat.id, edit) }
            // On first use, retain a pre-existing phone draft. Claim an empty host draft by revision.
            if (base == null && text.isNotEmpty() && host.text.isEmpty() && editor.text.text.toString() == text && !editor.staging) {
                wrote = true
                host = model.call { syncComposerText(chat.machine, chat.id, SharedComposerDraft(host.revision, text)) }
            }
            editor.draftUpdateRequired = null
            if (!editor.sharedDrafts || submission != editor.sharedSubmission || bases.getString(key(chat), null) != base) return
            if (editor.text.text.toString() != text || editor.staging) {
                // A write may have succeeded while the user was typing. The next edit builds on it.
                if (wrote && host.text == text) remember(chat, host)
                return
            }
            when {
                host.text == text -> {
                    remember(chat, host)
                    editor.conflictingDraft = null
                }
                (!dirty && base != null) || text.isEmpty() -> {
                    // A concurrent desktop edit survives sending or clearing an older phone draft.
                    if (!model.applySharedDraft(chat, editor, text, host.text)) return
                    remember(chat, host)
                    editor.conflictingDraft = null
                }
                else -> {
                    editor.conflictingDraft = host
                    return
                }
            }
            if (editor.text.text.toString() == host.text) bases.edit().remove("pending:" + key(chat)).apply()
        } finally {
            editor.syncLock.unlock()
        }
    }
}
