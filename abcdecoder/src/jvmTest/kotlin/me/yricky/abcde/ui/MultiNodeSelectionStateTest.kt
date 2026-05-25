package me.yricky.abcde.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class MultiNodeSelectionStateTest {
    @Test
    fun rangeOfClampsSelectionStartToLineLength() {
        val range = MultiNodeSelectionState.SelectionBound.from(0, 20) to
                MultiNodeSelectionState.SelectionBound.from(1, 2)

        val lineRange = range.rangeOf(0, "short")

        assertEquals(5, lineRange?.start)
        assertEquals(5, lineRange?.endExclusive)
    }
}
