package xyz.ekido.app

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/*
 * What there is to read in the app. Every number of the job of 29 December comes from ekido-core/experiments/results/
 * live-product-descriptions-20261229 (README, job.json and hosted-answers.jsonl), and the scores before training from
 * experiments/results/baselines (Qwen2.5-0.5B). Change them only together with the files they come from.
 */
private const val RIGHT = 47
private const val ASKED = 60

/** How a task's untrained model did on the recipe's own test, and the best result a job on the site has had. */
class Measured(val before: Int, val of: Int, val after: String? = null)
val MEASURED = mapOf(
    "ticket-sorter-hinglish" to Measured(35, 100),
    "invoice-fields" to Measured(0, 50),
    "product-descriptions" to Measured(0, 60, "47/60"),
    "faq-bot-hinglish" to Measured(0, 60),
    "review-sentiment" to Measured(51, 100, "76/100"),
)

/** One square for each test question of the job. The lit ones were answered right. */
@Composable
private fun Squares(modifier: Modifier = Modifier, right: Int = RIGHT, all: Int = ASKED) {
    var seen by remember { mutableStateOf(!android.animation.ValueAnimator.areAnimatorsEnabled()) }
    LaunchedEffect(Unit) { seen = true }
    val lit by animateFloatAsState(if (seen) right.toFloat() else 0f, tween(1_400), label = "squares")
    val on = look.saffron
    val off = look.rest
    Canvas(modifier.fillMaxWidth().aspectRatio(15f / 4f).clearAndSetSemantics { contentDescription = "$right / $all" }) {
        val gap = 4.dp.toPx()
        val side = (size.width - 14 * gap) / 15
        for (i in 0 until all) drawRoundRect(if (i < lit.toInt()) on else off, Offset(i % 15 * (side + gap), i / 15 * (side + gap)), Size(side, side), CornerRadius(1.5.dp.toPx()))
    }
}

/** The job of 29 December, as an example of a finished model where someone has none yet. */
@Composable
fun RealJob(open: () -> Unit) {
    Heading(stringResource(R.string.real_title), top = 40.dp)
    Press(open, Modifier.padding(horizontal = 16.dp).padding(top = 10.dp).fillMaxWidth(), shape = CardCorner) {
        Column(Modifier.fillMaxWidth().padding(20.dp)) {
            Text(stringResource(R.string.real_what), color = look.soft, style = Type.small)
            Row(Modifier.padding(top = 10.dp, bottom = 16.dp), Arrangement.spacedBy(10.dp), Alignment.Bottom) {
                Text("$RIGHT", color = look.ink, style = Type.number.copy(fontSize = 56.sp, lineHeight = 58.sp))
                Text(stringResource(R.string.real_right, ASKED), Modifier.padding(bottom = 8.dp), look.ink, style = Type.body)
            }
            Squares()
            Text(stringResource(R.string.real_before), Modifier.padding(top = 16.dp), look.soft, style = Type.body)
            Text(stringResource(R.string.real_open), Modifier.padding(top = 14.dp), look.saffronText, style = Type.lead)
        }
    }
}

/** One real job from the payment to the split, with answers it got right and one it didn't. */
@Composable
fun StoryPage(back: () -> Unit) = Page(null, back) {
    Words(stringResource(R.string.story_title), style = Type.hero, top = 16.dp)
    Words(stringResource(R.string.story_lead), color = look.soft, top = 12.dp)
    Squares(Modifier.padding(horizontal = 24.dp, vertical = 24.dp))

    Step(stringResource(R.string.payment), Moment.DONE, end = "₹116.82") { Said(stringResource(R.string.story_paid)) }
    Step(stringResource(R.string.stage_training), Moment.DONE, end = "3 min 12 s") { Said(stringResource(R.string.story_trained)) }
    Step(stringResource(R.string.stage_checking), Moment.DONE, end = "45 min") { Said(stringResource(R.string.story_checked)) }
    Step(stringResource(R.string.stage_passed), Moment.DONE, last = true, end = "78%") { Said(stringResource(R.string.story_passed)) }

    Heading(stringResource(R.string.story_answers), top = 36.dp)
    Answer("kurti · cotton · navy · L · side slits", "This kurti is made of cotton, has navy color, and comes in size L with side slits.", stringResource(R.string.answer_right), look.ink)
    Answer("notebook · paper · green · B5 · grid pages", "This notebook comes in green, is made of paper, and features grid pages.", stringResource(R.string.answer_missed), look.bad)
    Answer("desk lamp · aluminium · amber · 24 cm · adjustable arm", "…The lamp also comes with a battery pack that can…", stringResource(R.string.answer_untrained), look.bad)

    Heading(stringResource(R.string.story_money), top = 36.dp)
    Split()
    Said(stringResource(R.string.story_money_text), Side)

    Heading(stringResource(R.string.story_proof), top = 36.dp)
    Words(stringResource(R.string.story_proof_text), color = look.soft)
    Spacer(Modifier.height(12.dp))
    Item(stringResource(R.string.checker, 1), "0x778656…D1D0F4", stringResource(R.string.checker_passed), look.ink)
    Item(stringResource(R.string.checker, 2), "0x049D2C…637e87", stringResource(R.string.checker_passed), look.ink)
    Item(stringResource(R.string.model_print), "82f25e5b804b…aa3a06")

    Heading(stringResource(R.string.story_limits), top = 36.dp)
    Words(stringResource(R.string.story_limits_text), color = look.soft)
}

@Composable
private fun Said(text: String, modifier: Modifier = Modifier) = Text(text, modifier.padding(top = 4.dp), look.soft, style = Type.body)

@Composable
private fun Answer(given: String, said: String, verdict: String, color: Color) =
    Column(Modifier.padding(horizontal = 16.dp).padding(top = 10.dp).fillMaxWidth().lit(Corner).padding(18.dp)) {
        Text(given, color = look.soft, style = Type.small)
        Text(said, Modifier.padding(vertical = 8.dp), look.ink, style = Type.lead)
        Text(verdict, color = color, style = Type.small)
    }

/** Who got what of the job's ₹116.82, to scale. */
@Composable
private fun Split() {
    val parts = listOf(Triple(R.string.split_device, 89.10f, look.saffron), Triple(R.string.split_ekido, 9.90f, look.ink), Triple(R.string.split_gst, 17.82f, look.soft))
    Row(Modifier.padding(horizontal = 24.dp).padding(top = 10.dp, bottom = 12.dp).fillMaxWidth().height(12.dp).clip(Corner), Arrangement.spacedBy(2.dp)) {
        parts.forEach { (_, rupees, color) -> Box(Modifier.weight(rupees).height(12.dp).background(color)) }
    }
    parts.forEach { (name, rupees, color) ->
        Row(Modifier.padding(horizontal = 24.dp, vertical = 5.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(color))
            Text(stringResource(name), Modifier.weight(1f).padding(start = 12.dp), look.ink, style = Type.body)
            Text("₹%.2f".format(java.util.Locale.ENGLISH, rupees), color = look.ink, style = Type.figure)
        }
    }
}

/** The way from examples to a model, as numbered lines. */
@Composable
fun HowItWorks() {
    Heading(stringResource(R.string.how_title), top = 40.dp)
    listOf(R.string.how_1, R.string.how_2, R.string.how_3, R.string.how_4).forEachIndexed { i, step -> Numbered(i + 1, stringResource(step)) }
}

@Composable
private fun Numbered(n: Int, text: String) =
    Row(Modifier.padding(horizontal = 24.dp, vertical = 9.dp), Arrangement.spacedBy(18.dp)) {
        Text("$n", Modifier.width(16.dp), look.saffronText, style = Type.figure)
        Text(text, Modifier.weight(1f), look.ink, style = Type.body)
    }

/** A name and what it means, under a thin line. */
@Composable
fun Fact(title: String, text: String, ink: Color = look.ink, soft: Color = look.soft) =
    Column(Modifier.padding(horizontal = 24.dp).fillMaxWidth()) {
        Box(Modifier.fillMaxWidth().height(1.dp).background(ink.copy(alpha = 0.10f)))
        Text(title, Modifier.padding(top = 14.dp), ink, style = Type.lead)
        Text(text, Modifier.padding(top = 4.dp, bottom = 16.dp), soft, style = Type.body)
    }

/** Questions people ask. Only the question shows until it is touched. */
@Composable
fun Questions(vararg pairs: Pair<Int, Int>, ink: Color = look.ink, soft: Color = look.soft) {
    Text(stringResource(R.string.questions), Side.padding(top = 40.dp, bottom = 10.dp), ink, style = Type.lead)
    pairs.forEach { (question, answer) ->
        var open by rememberSaveable(question) { mutableStateOf(false) }
        val turn by animateFloatAsState(if (open) 1f else 0f, tween(180), label = "question")
        Column(Modifier.fillMaxWidth().clickable(role = Role.Button) { open = !open }.padding(horizontal = 24.dp)) {
            Box(Modifier.fillMaxWidth().height(1.dp).background(ink.copy(alpha = 0.10f)))
            Row(Modifier.fillMaxWidth().padding(vertical = 16.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
                Text(stringResource(question), Modifier.weight(1f), ink, style = Type.body)
                Canvas(Modifier.size(12.dp)) {
                    val half = size.width / 2
                    drawLine(soft, Offset(0f, half), Offset(size.width, half), 1.5.dp.toPx())
                    drawLine(soft, Offset(half, half * turn), Offset(half, size.height - half * turn), 1.5.dp.toPx())
                }
            }
            AnimatedVisibility(open) { Text(stringResource(answer), Modifier.padding(bottom = 18.dp, end = 28.dp), soft, style = Type.body) }
        }
    }
}

/** What is worth explaining, for whoever looks for it under Account. */
@Composable
fun HelpPage(back: () -> Unit, site: () -> Unit) = Page(stringResource(R.string.help), back) {
    HowItWorks()
    Questions(R.string.q_examples to R.string.a_examples, R.string.q_language to R.string.a_language, R.string.q_miss to R.string.a_miss, R.string.q_see to R.string.a_see, R.string.q_cost to R.string.a_cost, R.string.q_real to R.string.a_real)
    Quiet(stringResource(R.string.more_on_site), onClick = site)
}

/** How a phone earns, one step behind the Earn tab. */
@Composable
fun EarningPage(back: () -> Unit) = Page(stringResource(R.string.how_earning), back) { EarnStory(look.ink, look.soft) }

/** What a task is good for, and what has been measured on it so far. */
@Composable
fun AboutTask(id: String, story: () -> Unit) {
    val good = when (id) {
        "ticket-sorter-hinglish" -> R.string.good_tickets
        "invoice-fields" -> R.string.good_invoices
        "product-descriptions" -> R.string.good_products
        "faq-bot-hinglish" -> R.string.good_faq
        "review-sentiment" -> R.string.good_reviews
        else -> null
    }
    if (good != null) { Heading(stringResource(R.string.good_for)); Words(stringResource(good), color = look.soft) }
    val m = MEASURED[id] ?: return
    Heading(stringResource(R.string.measured))
    Spacer(Modifier.height(8.dp))
    Item(stringResource(R.string.before_training), stringResource(R.string.before_text), "${m.before}/${m.of}", look.ink)
    if (m.after != null) Item(stringResource(R.string.after_training), stringResource(if (id == "product-descriptions") R.string.after_products else R.string.after_reviews), m.after, look.saffronText, onClick = if (id == "product-descriptions") story else null)
    else Words(stringResource(R.string.not_measured), style = Type.small, color = look.soft, top = 8.dp)
}

@Composable
private fun EarnStory(ink: Color, soft: Color) {
    Text(stringResource(R.string.earn_title), Side.padding(top = 40.dp, bottom = 10.dp), ink, style = Type.lead)
    Fact(stringResource(R.string.earn_1), stringResource(R.string.earn_1_text), ink, soft)
    Fact(stringResource(R.string.earn_2), stringResource(R.string.earn_2_text), ink, soft)
    Fact(stringResource(R.string.earn_3), stringResource(R.string.earn_3_text), ink, soft)
    Fact(stringResource(R.string.proof_title), stringResource(R.string.proof_text), ink, soft)
    Questions(R.string.q_battery to R.string.a_battery, R.string.q_photos to R.string.a_photos, R.string.q_data to R.string.a_data, R.string.q_payout to R.string.a_payout, R.string.q_stop to R.string.a_stop, ink = ink, soft = soft)
}
