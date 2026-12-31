//! English or Hindi. Screens write English; the text helpers look the Hindi up here.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static HINDI: AtomicBool = AtomicBool::new(false);
const FILE: &str = "language";

pub fn hindi() -> bool {
    HINDI.load(Ordering::Relaxed)
}

/// Reads the language chosen last time.
pub fn load(data_dir: &Path) {
    let chosen = std::fs::read_to_string(data_dir.join(FILE)).unwrap_or_default();
    HINDI.store(chosen.trim() == "hi", Ordering::Relaxed);
}

pub fn switch(data_dir: &Path) {
    let now = !hindi();
    HINDI.store(now, Ordering::Relaxed);
    let _ = std::fs::write(data_dir.join(FILE), if now { "hi" } else { "en" });
}

/// The text in the chosen language. Anything without a translation stays as it is.
pub fn tr(text: &str) -> String {
    if hindi()
        && let Some((_, hi)) = TABLE.iter().find(|(en, _)| *en == text)
    {
        return (*hi).to_string();
    }
    text.to_string()
}

/// For sentences with numbers in them.
pub fn say(en: String, hi: String) -> String {
    if hindi() { hi } else { en }
}

const TABLE: &[(&str, &str)] = &[
    ("Email to invite", "आमंत्रित करने का ईमेल"),
    ("An example", "एक उदाहरण"),
    ("Its right answer", "इसका सही जवाब"),
    ("you@example.com", "you@example.com"),
    ("Paste the sign-in link here", "साइन-इन लिंक यहाँ पेस्ट करें"),
    ("Team name", "टीम का नाम"),
    ("Type something for your model", "अपने मॉडल के लिए कुछ लिखें"),
    ("Earn", "कमाई"),
    ("Assistant", "सहायक"),
    ("Train", "ट्रेन"),
    ("Models", "मॉडल"),
    ("Account", "खाता"),
    ("Settings", "सेटिंग"),
    ("TEST NETWORK", "टेस्ट नेटवर्क"),
    ("Paused", "रुका हुआ"),
    ("Ready", "तैयार"),
    ("Working", "काम जारी"),
    ("Installing", "इंस्टॉल हो रहा है"),
    ("Start earning", "कमाई शुरू करें"),
    ("Pause", "रोकें"),
    ("Pause manually", "खुद रोकें"),
    ("Install", "इंस्टॉल करें"),
    ("Ready to start earning", "कमाई शुरू करने के लिए तैयार"),
    ("Ready and waiting for a job", "तैयार, काम का इंतज़ार"),
    ("Connecting to the test network…", "टेस्ट नेटवर्क से जुड़ रहा है…"),
    ("Pause while gaming", "गेम के समय रोकें"),
    (
        "Pauses for recognised games",
        "पहचाने गए गेम चलने पर रुक जाता है",
    ),
    ("Earnings", "कमाई का हिसाब"),
    ("Refresh", "ताज़ा करें"),
    ("Today", "आज"),
    ("All time", "अब तक"),
    ("Last 1,000 payouts", "पिछले 1,000 भुगतान"),
    ("Couldn't check earnings", "कमाई की जाँच नहीं हो सकी"),
    ("GPU information unavailable", "GPU जानकारी उपलब्ध नहीं है"),
    ("Link PC", "PC जोड़ें"),
    ("Not now", "अभी नहीं"),
    ("unknown", "पता नहीं"),
    ("Bulk runs", "बल्क काम"),
    ("Test money", "टेस्ट पैसा"),
    ("· Test money", "· टेस्ट पैसा"),
    ("Training comes first", "ट्रेनिंग पहले आती है"),
    (
        "Test money · Training comes first",
        "टेस्ट पैसा · ट्रेनिंग पहले आती है",
    ),
    ("Resume", "फिर शुरू करें"),
    ("Join", "जुड़ें"),
    ("Not joined yet", "अभी जुड़े नहीं हैं"),
    ("Ready for bulk pieces", "बल्क काम के लिए तैयार"),
    ("Bulk engine not installed", "बल्क इंजन इंस्टॉल नहीं है"),
    ("Waiting for a bulk piece", "बल्क काम का इंतज़ार"),
    ("Paused by you", "आपने रोका हुआ है"),
    ("Paused — training comes first", "रुका हुआ — ट्रेनिंग पहले आती है"),
    ("Paused — game running", "रुका हुआ — गेम चल रहा है"),
    ("Paused — GPU warm", "रुका हुआ — GPU गर्म है"),
    ("Paused — unplugged", "रुका हुआ — चार्जर जुड़ा नहीं है"),
    ("Paused — metered network", "रुका हुआ — लिमिटेड नेटवर्क"),
    (
        "Paused — network or power unknown",
        "रुका हुआ — नेटवर्क या पावर पता नहीं",
    ),
    ("Paused — press Start earning", "रुका हुआ — कमाई शुरू करें दबाएँ"),
    (
        "Model check failed — piece returned",
        "मॉडल जाँच फ़ेल — काम लौटाया गया",
    ),
    (
        "Piece sent — checking earnings",
        "काम भेजा गया — कमाई देख रहे हैं",
    ),
    (
        "Piece failed — returned to server",
        "काम फ़ेल — सर्वर को लौटाया गया",
    ),
    ("Register again", "फिर से रजिस्टर करें"),
    (
        "Join with an invite code to answer bulk rows when this PC isn't training.",
        "जब यह PC ट्रेन नहीं कर रहा हो, तब बल्क काम के लिए इनवाइट कोड से जुड़ें।",
    ),
    (
        "Saved bulk key could not be unlocked. Register again to get a new device ID.",
        "सेव की गई बल्क कुंजी खुल नहीं सकी। नए डिवाइस ID के लिए फिर से रजिस्टर करें।",
    ),
    ("Invite code", "इनवाइट कोड"),
    ("Light", "लाइट"),
    ("Dark", "डार्क"),
    ("Start with Windows", "Windows के साथ शुरू करें"),
    (
        "Opens Ekido beside the clock when you sign in",
        "साइन इन करने पर घड़ी के पास खुलता है",
    ),
    ("Advanced", "एडवांस सेटिंग"),
    ("GPU", "GPU"),
    (
        "CPU mode · No NVIDIA GPU detected",
        "CPU मोड · कोई NVIDIA GPU नहीं मिला",
    ),
    ("Temperature", "तापमान"),
    ("Load", "लोड"),
    ("Memory", "मेमोरी"),
    ("View proof on BaseScan", "BaseScan पर प्रमाण देखें"),
    ("Ask the assistant", "सहायक से पूछें"),
    ("No payouts yet", "अभी कोई कमाई नहीं"),
    ("Update kit for ₹ earnings", "₹ कमाई देखने के लिए किट अपडेट करें"),
    ("Account linked", "खाता जुड़ा हुआ है"),
    ("Edit", "बदलें"),
    ("Close", "बंद करें"),
    ("Games to pause for", "जिन गेम पर रोकें"),
    ("Language", "भाषा"),
    ("Appearance", "रंग-रूप"),
    ("Resume delay (seconds)", "दोबारा शुरू होने में देरी (सेकंड)"),
    ("Coordinator address", "कोऑर्डिनेटर पता"),
    ("Price per step (test USDC)", "हर स्टेप की कीमत (test USDC)"),
    (
        "Extra games to pause for (comma-separated .exe)",
        "गेम के नाम (कॉमा से अलग .exe)",
    ),
    ("Install Ekido", "Ekido इंस्टॉल करें"),
    ("Installing…", "इंस्टॉल हो रहा है…"),
    ("Retry", "फिर कोशिश करें"),
    ("Retry install", "फिर से इंस्टॉल करें"),
    ("Needs attention", "ध्यान दें"),
    ("Not set up yet", "अभी सेटअप नहीं हुआ"),
    ("Setting up", "सेटअप हो रहा है"),
    ("Provider", "प्रोवाइडर"),
    (
        "Test money on Base Sepolia · no real funds.",
        "Base Sepolia पर टेस्ट पैसा · असली पैसा नहीं।",
    ),
    ("▶ Activity log", "▶ गतिविधि"),
    ("▼ Activity log", "▼ गतिविधि"),
    ("Save settings", "सेटिंग सेव करें"),
    ("Display name", "दिखने वाला नाम"),
    (
        "Closing hides Ekido beside the clock. Quit from the tray to stop.",
        "बंद करने पर Ekido घड़ी के पास छिप जाता है। रोकने के लिए वहीं से Quit करें।",
    ),
    ("Sign in to use the assistant", "सहायक के लिए साइन इन करें"),
    ("Sign in to get a price", "कीमत देखने के लिए साइन इन करें"),
    (
        "Sign in to see your models",
        "अपने मॉडल देखने के लिए साइन इन करें",
    ),
    ("Sign in to your account", "अपने खाते में साइन इन करें"),
    (
        "We email you a link. No password, and no website needed.",
        "हम आपको ईमेल से लिंक भेजते हैं। न पासवर्ड, न वेबसाइट।",
    ),
    ("Email me a sign-in link", "साइन-इन लिंक ईमेल करें"),
    (
        "Already have the email? Paste its link below.",
        "ईमेल आ चुका है? उसका लिंक नीचे पेस्ट करें।",
    ),
    ("Sign in", "साइन इन"),
    ("Sign out", "साइन आउट"),
    ("What should your model do?", "आपका मॉडल क्या काम करे?"),
    ("Back", "वापस"),
    ("Choose CSV file", "CSV फ़ाइल चुनें"),
    ("Try with sample data", "नमूना डेटा से आज़माएँ"),
    ("Type them here", "यहीं टाइप करें"),
    ("Add this example", "यह उदाहरण जोड़ें"),
    ("Use these examples", "ये उदाहरण इस्तेमाल करें"),
    ("Upload and see the price", "अपलोड करें और कीमत देखें"),
    ("What is sent", "क्या भेजा जाएगा"),
    (
        "Personal details are removed on this PC. Unusual names can be missed, so look through the rows.",
        "निजी जानकारी इसी PC पर हटाई जाती है। कुछ नाम छूट सकते हैं, इसलिए पंक्तियाँ देख लें।",
    ),
    (
        "☐ Upload the file as it is, with personal details",
        "☐ फ़ाइल जैसी है वैसी भेजें, निजी जानकारी सहित",
    ),
    (
        "☑ Upload the file as it is, with personal details",
        "☑ फ़ाइल जैसी है वैसी भेजें, निजी जानकारी सहित",
    ),
    ("Pay and train", "भुगतान करें और ट्रेन करें"),
    ("Get a new price", "नई कीमत लें"),
    (
        "Payments are in test mode: no real money moves.",
        "भुगतान टेस्ट मोड में है: असली पैसा नहीं कटता।",
    ),
    ("These prices are provisional.", "ये कीमतें अभी अस्थायी हैं।"),
    ("How it works", "यह कैसे काम करता है"),
    (
        "1. Bring 100 or more examples, each with the right answer.",
        "1. 100 या ज़्यादा उदाहरण लाएँ, हर एक सही जवाब के साथ।",
    ),
    (
        "2. See the price and pay. The money is held, not spent.",
        "2. कीमत देखें और भुगतान करें। पैसा रोका जाता है, खर्च नहीं होता।",
    ),
    (
        "3. Idle computers train your model. If one stops, the next carries on.",
        "3. खाली कंप्यूटर आपका मॉडल ट्रेन करते हैं। एक रुके तो दूसरा जारी रखता है।",
    ),
    (
        "4. Separate checkers test it. If it misses the bar, you get everything back.",
        "4. अलग जाँचकर्ता इसे परखते हैं। पास न हो तो पूरा पैसा वापस।",
    ),
    ("Your models and jobs", "आपके मॉडल और काम"),
    (
        "Nothing yet. Train your first model.",
        "अभी कुछ नहीं। अपना पहला मॉडल ट्रेन करें।",
    ),
    ("All models", "सभी मॉडल"),
    ("Download model", "मॉडल डाउनलोड करें"),
    ("Get the invoice", "बिल डाउनलोड करें"),
    ("Try it", "आज़माएँ"),
    ("Ask", "पूछें"),
    ("Send", "भेजें"),
    ("Train this", "इसे ट्रेन करें"),
    ("Starting", "शुरू हो रहा है"),
    ("Training", "ट्रेनिंग"),
    ("Checking quality", "गुणवत्ता जाँच"),
    ("Missed the bar — refunded", "पास नहीं हुआ — पैसा वापस"),
    ("Cancelled", "रद्द"),
    ("In progress", "जारी"),
    ("Team", "टीम"),
    ("Name your team", "अपनी टीम का नाम रखें"),
    ("Create team", "टीम बनाएँ"),
    ("Invite", "आमंत्रित करें"),
    ("Remove", "हटाएँ"),
    ("Tap again to remove", "हटाने के लिए फिर दबाएँ"),
    ("API keys", "API कुंजियाँ"),
    ("Make a test key", "टेस्ट कुंजी बनाएँ"),
    ("Copy", "कॉपी करें"),
    ("Revoke", "रद्द करें"),
    ("Tap again to revoke", "रद्द करने के लिए फिर दबाएँ"),
    ("No keys yet.", "अभी कोई कुंजी नहीं।"),
    (
        "Copy it now. It is shown only this once.",
        "अभी कॉपी कर लें। यह एक ही बार दिखती है।",
    ),
    ("Plan", "प्लान"),
    ("Your data", "आपका डेटा"),
    ("Get a copy of my data", "मेरे डेटा की कॉपी लें"),
    ("Delete my account", "मेरा खाता मिटाएँ"),
    (
        "This removes your account for good. Type DELETE, then press the button.",
        "इससे खाता हमेशा के लिए मिट जाएगा। DELETE लिखें, फिर बटन दबाएँ।",
    ),
    // Ekido for Mac
    ("Join with an invite code", "इनवाइट कोड से जुड़ें"),
    (
        "Your Mac answers rows for AI runs while it is plugged in, and you earn.",
        "चार्जर लगा रहने पर आपका Mac AI के सवालों के जवाब देता है, और आप कमाते हैं।",
    ),
    ("Joining…", "जुड़ रहा है…"),
    ("Checking the model", "मॉडल की जाँच"),
    ("Downloading the model", "मॉडल डाउनलोड हो रहा है"),
    ("Answering", "जवाब दे रहा है"),
    ("Sending the answers", "जवाब भेज रहा है"),
    ("Paused — too warm", "रुका हुआ — बहुत गर्म है"),
    ("Paused — no internet", "रुका हुआ — इंटरनेट नहीं है"),
    (
        "Paused — other apps need this Mac",
        "रुका हुआ — दूसरे ऐप को यह Mac चाहिए",
    ),
    (
        "Closing this window doesn't stop Ekido. Quit it to stop.",
        "खिड़की बंद करने से Ekido नहीं रुकता। रोकने के लिए Quit करें।",
    ),
    (
        "macOS didn't give Ekido its key. Press Start and choose Always Allow.",
        "macOS ने Ekido को उसकी कुंजी नहीं दी। Start दबाएँ और Always Allow चुनें।",
    ),
    (
        "Ekido is already open on this Mac.",
        "Ekido इस Mac पर पहले से खुला है।",
    ),
    ("Enter your invite code.", "अपना इनवाइट कोड डालें।"),
    (
        "That invite code isn't valid or was already used.",
        "यह इनवाइट कोड सही नहीं है या पहले इस्तेमाल हो चुका है।",
    ),
    (
        "Could not reach bulk server.",
        "Ekido के सर्वर से बात नहीं हो पाई।",
    ),
    ("Could not send bulk result.", "जवाब नहीं भेजे जा सके।"),
    (
        "That piece's deadline passed before it could finish.",
        "हिस्सा पूरा होने से पहले उसका समय निकल गया।",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_is_remembered() {
        let folder = std::env::temp_dir().join("ekido-language-test");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(FILE), "en").unwrap();
        load(&folder);
        assert_eq!(tr("Sign out"), "Sign out");
        switch(&folder);
        load(&folder);
        assert_eq!(tr("Sign out"), "साइन आउट");
        assert_eq!(tr("no translation"), "no translation");
        switch(&folder);
    }
}
