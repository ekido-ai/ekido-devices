package xyz.ekido.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class BringTest {
    private val task = Task("t", "Sort", "classify", "text", "label", listOf("refund", "question"), 0.8, "")
    private fun rows(n: Int) = List(n) { Example("row $it", if (it % 2 == 0) "refund" else "Question") }
    private fun sent(rows: List<Example>) = rows.map { Clean(it.input, it.answer, emptyMap()) }
    private fun wrong(rows: List<Example>) = Bring.faults(rows, sent(rows), task).map { it.what }

    @Test fun readsQuotesCommasAndLineEnds() {
        assertEquals(listOf(listOf("a", "b"), listOf("x, \"y\"\nz", "2"), listOf("", "3")), Bring.cells("\uFEFFa,b\r\n\"x, \"\"y\"\"\nz\",2\n\n,3"))
        assertNull(Bring.cells("a,b\n\"never closed,2"))
    }

    @Test fun findsTheColumnsInAnyOrder() {
        val (rows, fault) = Bring.read("Split,LABEL,Text\ntest,refund,where is it\ntrain,question,when", task)
        assertNull(fault)
        assertEquals(listOf(Example("where is it", "refund", true), Example("when", "question", false)), rows)
        assertEquals(Wrong.COLUMNS, Bring.read("a,b\n1,2", task).second?.what)
        assertEquals(Wrong.NO_ROWS, Bring.read("text,label", task).second?.what)
    }

    @Test fun keepsEnoughRowsBackAndLosesNone() {
        for (n in listOf(40, 41, 99, 100, 101, 1_000, 19_999)) {
            val all = rows(n)
            val (train, test) = Bring.parted(all, all)
            assertEquals(maxOf(20, n / 5), test.size)
            assertEquals(all.toSet(), (train + test).toSet())
            assertEquals(n, train.size + test.size)
        }
    }

    @Test fun takesTheFilesOwnSplit() {
        val all = rows(50).mapIndexed { i, r -> r.copy(test = i < 20) }
        assertEquals(20, Bring.parted(all, all).second.size)
        assertTrue(wrong(all).isEmpty())
        assertEquals(listOf(Wrong.TOO_FEW_TEST), wrong(all.mapIndexed { i, r -> r.copy(test = i < 19) }))
    }

    @Test fun saysWhatIsWrong() {
        assertTrue(wrong(rows(40)).isEmpty())
        assertEquals(listOf(Wrong.TOO_FEW), wrong(rows(39)))
        assertEquals(listOf(Fault(Wrong.LABEL, 4)), rows(40).toMutableList().also { it[3] = Example("new", "other") }.let { Bring.faults(it, sent(it), task) })
        assertEquals(listOf(Wrong.EMPTY), wrong(rows(40).toMutableList().also { it[3] = Example("", "refund") }))
        val twice = rows(40).map { it.copy(test = false) } + rows(20).map { it.copy(test = true) }
        assertEquals(listOf(Fault(Wrong.LEAK, 20)), Bring.faults(twice, sent(twice), task))
    }
}
