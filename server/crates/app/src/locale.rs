//! Every text the server writes for people, in their language. Nowhere else: a test refuses
//! Cyrillic in other modules.

use crate::me::CardLanguage;
use jiff::civil::Date;

/// What the server says in one of the app's languages (ADR 0055): notifications, the coach. Each
/// sentence is whole, so each language orders it and applies its own grammar.
pub struct Texts {
    pub words: fn(i64) -> String,
    pub day: fn(Date) -> String,
    pub quoted: fn(&str) -> String,
    pub left_in_deck: fn(&str, &str) -> String,
    pub today_for_deadline: fn(&str, &str, &str) -> String,
    pub today_in_decks: fn(&str, &str) -> String,
    pub report_yesterday: fn(&str, usize, usize) -> String,
    pub report_on: fn(&str, &str, usize, usize) -> String,
    pub deadline_today: fn(&str) -> String,
    pub deadline_ready: fn(&str) -> String,
    pub deadline_left: fn(&str, &str) -> String,
    pub study_day: &'static str,
    pub lesson_waits: &'static str,
    pub deadline_title: &'static str,
    pub words_title: &'static str,
    pub report_title: &'static str,
    pub not_yet_title: &'static str,
    pub still_time: &'static str,
    /// After a missed promised day (ADR 0074): never miss twice, five minutes count.
    pub never_twice: &'static str,
    pub mentor_demo_reply: &'static str,
    pub mentor_streak_none: &'static str,
    pub mentor_streak_weeks: fn(usize) -> String,
    pub mentor_learner_name: &'static str,
}

/// An account with no language yet reads Russian, as everyone did before there was a choice.
pub fn texts(language: Option<&str>) -> &'static Texts {
    match language {
        Some("en") => &EN,
        Some("uz") => &UZ,
        Some("kk") => &KK,
        Some("ky") => &KY,
        Some("tg") => &TG,
        _ => &RU,
    }
}

fn russian_words(n: i64) -> String {
    let word = match (n % 10, n % 100) {
        (1, tens) if tens != 11 => "слово",
        (2..=4, tens) if !(12..=14).contains(&tens) => "слова",
        _ => "слов",
    };
    format!("{n}\u{a0}{word}")
}

fn month(names: &'static str, day: Date) -> &'static str {
    names.split(' ').nth(day.month() as usize - 1).unwrap_or_default()
}

/// What stands in for a translation when no model is set up.
pub fn demo_meaning(word: &str, language: CardLanguage) -> String {
    match language {
        CardLanguage::Ru => format!("перевод «{word}» (демо)"),
        CardLanguage::Uz => format!("«{word}» tarjimasi (demo)"),
        CardLanguage::Kk => format!("«{word}» аудармасы (демо)"),
        CardLanguage::Ky => format!("«{word}» котормосу (демо)"),
        CardLanguage::Tg => format!("тарҷумаи «{word}» (демо)"),
    }
}

const RU_MONTHS: &str = "января февраля марта апреля мая июня июля августа сентября октября ноября декабря";
const EN_MONTHS: &str = "January February March April May June July August September October November December";
const UZ_MONTHS: &str = "yanvar fevral mart aprel may iyun iyul avgust sentabr oktabr noyabr dekabr";
const KK_MONTHS: &str = "қаңтар ақпан наурыз сәуір мамыр маусым шілде тамыз қыркүйек қазан қараша желтоқсан";
const KY_MONTHS: &str = "январь февраль март апрель май июнь июль август сентябрь октябрь ноябрь декабрь";
const TG_MONTHS: &str = "январ феврал март апрел май июн июл август сентябр октябр ноябр декабр";

static RU: Texts = Texts {
    words: russian_words,
    day: |d| format!("{} {}", d.day(), month(RU_MONTHS, d)),
    quoted: |t| format!("«{t}»"),
    left_in_deck: |w, t| format!("Осталось {w} в «{t}»."),
    today_for_deadline: |w, t, d| format!("Сегодня {w} по «{t}», чтобы успеть к {d}."),
    today_in_decks: |w, ts| format!("Сегодня {w}: {ts}."),
    report_yesterday: |g, a, b| format!("Вчера в «{g}»: {a} из {b} сдержали обещание."),
    report_on: |d, g, a, b| format!("{d} в «{g}»: {a} из {b} сдержали обещание."),
    deadline_today: |t| format!("Сегодня срок «{t}»."),
    deadline_ready: |t| format!("Сегодня срок «{t}»: вы готовы."),
    deadline_left: |t, w| format!("Сегодня срок «{t}»: осталось {w}."),
    study_day: "Сегодня день занятий",
    lesson_waits: "Вас ждёт урок.",
    deadline_title: "Срок — сегодня",
    words_title: "Слова к уроку",
    report_title: "Отчёт группы",
    not_yet_title: "Сегодня ещё не занимались",
    still_time: "Ещё есть время сдержать обещание.",
    never_twice: "Вчера не получилось — сегодня важно. Даже 5 минут считаются.",
    mentor_demo_reply: "Отлично, что ты здесь! Загляни в «Сегодня» — там твои карточки для повторения ждут тебя.",
    mentor_streak_none: "нет",
    mentor_streak_weeks: |n| format!("{n}\u{a0}нед."),
    mentor_learner_name: "учащийся",
};

static EN: Texts = Texts {
    words: |n| format!("{n}\u{a0}{}", if n == 1 { "word" } else { "words" }),
    day: |d| format!("{} {}", month(EN_MONTHS, d), d.day()),
    quoted: |t| format!("“{t}”"),
    left_in_deck: |w, t| format!("{w} left in “{t}”."),
    today_for_deadline: |w, t, d| format!("Today: {w} from “{t}”, to be ready by {d}."),
    today_in_decks: |w, ts| format!("Today: {w}: {ts}."),
    report_yesterday: |g, a, b| format!("Yesterday in “{g}”: {a} of {b} kept their promise."),
    report_on: |d, g, a, b| format!("{d} in “{g}”: {a} of {b} kept their promise."),
    deadline_today: |t| format!("“{t}” is due today."),
    deadline_ready: |t| format!("“{t}” is due today: you're ready."),
    deadline_left: |t, w| format!("“{t}” is due today: {w} left."),
    study_day: "Today is a study day",
    lesson_waits: "A lesson is waiting for you.",
    deadline_title: "Due today",
    words_title: "Words for the lesson",
    report_title: "Group report",
    not_yet_title: "You haven't studied today",
    still_time: "There's still time to keep your promise.",
    never_twice: "Yesterday didn't work out, so today matters. Even 5 minutes count.",
    mentor_demo_reply: "Great to see you! Head to Today — your review cards are waiting.",
    mentor_streak_none: "none yet",
    mentor_streak_weeks: |n| format!("{n} week(s)"),
    mentor_learner_name: "learner",
};

static UZ: Texts = Texts {
    words: |n| format!("{n}\u{a0}ta so‘z"),
    day: |d| format!("{}-{}", d.day(), month(UZ_MONTHS, d)),
    quoted: |t| format!("«{t}»"),
    left_in_deck: |w, t| format!("«{t}»da {w} qoldi."),
    today_for_deadline: |w, t, d| format!("Bugun «{t}»dan {w}, {d} gacha ulgurish uchun."),
    today_in_decks: |w, ts| format!("Bugun {w}: {ts}."),
    report_yesterday: |g, a, b| format!("Kecha «{g}»da: {b} tadan {a} tasi va’dasida turdi."),
    report_on: |d, g, a, b| format!("{d}, «{g}»da: {b} tadan {a} tasi va’dasida turdi."),
    deadline_today: |t| format!("Bugun «{t}» muddati."),
    deadline_ready: |t| format!("Bugun «{t}» muddati: siz tayyorsiz."),
    deadline_left: |t, w| format!("Bugun «{t}» muddati: {w} qoldi."),
    study_day: "Bugun shug‘ullanish kuni",
    lesson_waits: "Sizni dars kutmoqda.",
    deadline_title: "Muddat bugun",
    words_title: "Dars uchun so‘zlar",
    report_title: "Guruh hisoboti",
    not_yet_title: "Bugun hali shug’ullanmadingiz",
    still_time: "Va’dada turishga hali vaqt bor.",
    never_twice: "Kecha bo‘lmadi — bugun muhim. Hatto 5 daqiqa ham hisoblanadi.",
    mentor_demo_reply: "Yaxshi kelding! Bugun bo’limiga o’ting — takrorlash kartochkalaring kutmoqda.",
    mentor_streak_none: "yo’q",
    mentor_streak_weeks: |n| format!("{n} hafta"),
    mentor_learner_name: "o’quvchi",
};

static KK: Texts = Texts {
    words: |n| format!("{n}\u{a0}сөз"),
    day: |d| format!("{} {}", d.day(), month(KK_MONTHS, d)),
    quoted: |t| format!("«{t}»"),
    left_in_deck: |w, t| format!("«{t}» жинағында {w} қалды."),
    today_for_deadline: |w, t, d| format!("Бүгін «{t}» бойынша {w}, {d} дейін үлгеру үшін."),
    today_in_decks: |w, ts| format!("Бүгін {w}: {ts}."),
    report_yesterday: |g, a, b| format!("Кеше «{g}» тобында: {b} ішінен {a} уәдесінде тұрды."),
    report_on: |d, g, a, b| format!("{d}, «{g}» тобында: {b} ішінен {a} уәдесінде тұрды."),
    deadline_today: |t| format!("Бүгін «{t}» мерзімі."),
    deadline_ready: |t| format!("Бүгін «{t}» мерзімі: сіз дайынсыз."),
    deadline_left: |t, w| format!("Бүгін «{t}» мерзімі: {w} қалды."),
    study_day: "Бүгін оқу күні",
    lesson_waits: "Сізді сабақ күтіп тұр.",
    deadline_title: "Мерзім бүгін",
    words_title: "Сабаққа сөздер",
    report_title: "Топ есебі",
    not_yet_title: "Бүгін әлі оқымадыңыз",
    still_time: "Уәдеңізде тұруға әлі уақыт бар.",
    never_twice: "Кеше болмады — бүгін маңызды. 5 минут та есептеледі.",
    mentor_demo_reply: "Бүгін бетіне өт — қайталауға арналған карточкаларың күтіп тұр.",
    mentor_streak_none: "жоқ",
    mentor_streak_weeks: |n| format!("{n} апта"),
    mentor_learner_name: "оқушы",
};

static KY: Texts = Texts {
    words: |n| format!("{n}\u{a0}сөз"),
    day: |d| format!("{}-{}", d.day(), month(KY_MONTHS, d)),
    quoted: |t| format!("«{t}»"),
    left_in_deck: |w, t| format!("«{t}» топтомунда {w} калды."),
    today_for_deadline: |w, t, d| format!("Бүгүн «{t}» боюнча {w}, {d} чейин үлгүрүү үчүн."),
    today_in_decks: |w, ts| format!("Бүгүн {w}: {ts}."),
    report_yesterday: |g, a, b| format!("Кечээ «{g}» тобунда: {b} ичинен {a} убадасын аткарды."),
    report_on: |d, g, a, b| format!("{d}, «{g}» тобунда: {b} ичинен {a} убадасын аткарды."),
    deadline_today: |t| format!("Бүгүн «{t}» мөөнөтү."),
    deadline_ready: |t| format!("Бүгүн «{t}» мөөнөтү: сиз даярсыз."),
    deadline_left: |t, w| format!("Бүгүн «{t}» мөөнөтү: {w} калды."),
    study_day: "Бүгүн окуу күнү",
    lesson_waits: "Сизди сабак күтүп турат.",
    deadline_title: "Мөөнөт бүгүн",
    words_title: "Сабакка сөздөр",
    report_title: "Топтун отчету",
    not_yet_title: "Бүгүн али окуй элексиз",
    still_time: "Убадаңызды аткарууга дагы убакыт бар.",
    never_twice: "Кечээ болгон жок — бүгүн маанилүү. 5 мүнөт да эсептелет.",
    mentor_demo_reply: "Бүгүн бетине өт — кайталоо карточкаларың күтүп жатат.",
    mentor_streak_none: "жок",
    mentor_streak_weeks: |n| format!("{n} апта"),
    mentor_learner_name: "окуучу",
};

static TG: Texts = Texts {
    words: |n| format!("{n}\u{a0}калима"),
    day: |d| format!("{} {}", d.day(), month(TG_MONTHS, d)),
    quoted: |t| format!("«{t}»"),
    left_in_deck: |w, t| format!("Дар «{t}» {w} монд."),
    today_for_deadline: |w, t, d| format!("Имрӯз {w} аз «{t}», то {d} расидан."),
    today_in_decks: |w, ts| format!("Имрӯз {w}: {ts}."),
    report_yesterday: |g, a, b| format!("Дирӯз дар «{g}»: {a} аз {b} ба ваъда вафо карданд."),
    report_on: |d, g, a, b| format!("{d} дар «{g}»: {a} аз {b} ба ваъда вафо карданд."),
    deadline_today: |t| format!("Имрӯз мӯҳлати «{t}»."),
    deadline_ready: |t| format!("Имрӯз мӯҳлати «{t}»: шумо омодаед."),
    deadline_left: |t, w| format!("Имрӯз мӯҳлати «{t}»: {w} монд."),
    study_day: "Имрӯз рӯзи машғулият аст",
    lesson_waits: "Шуморо дарс интизор аст.",
    deadline_title: "Мӯҳлат имрӯз",
    words_title: "Калимаҳо барои дарс",
    report_title: "Ҳисоботи гурӯҳ",
    not_yet_title: "Имрӯз ҳанӯз машғул нашудед",
    still_time: "Барои вафо ба ваъда ҳанӯз вақт ҳаст.",
    never_twice: "Дирӯз нашуд — имрӯз муҳим аст. Ҳатто 5 дақиқа ҳам ҳисоб мешавад.",
    mentor_demo_reply: "Ба Имрӯз равед — корточкаҳои такрори шумо мунтазиранд.",
    mentor_streak_none: "нест",
    mentor_streak_weeks: |n| format!("{n} ҳафта"),
    mentor_learner_name: "хонанда",
};
