package io.github.behzade.farcaster.mobile

import io.github.behzade.farcaster.mobile.core.Row
import io.github.behzade.farcaster.mobile.core.RowKind

internal fun hasLegacyEcho(rows: List<Row>, firstNewRow: ULong?, text: String): Boolean {
    val start = firstNewRow ?: return false
    // Older desktops can expose a backend receipt before the phone's submission ID is available.
    // Only hide the local bubble. The receipt and retry state still require an exact ID.
    return rows.asSequence()
        .takeWhile { it.index >= start }
        .filter { row ->
            row.kind == RowKind.USER && row.text == text && row.attachments.isEmpty() &&
                row.submissionId?.startsWith("mobile-") != true
        }
        .take(2)
        .count() == 1
}
