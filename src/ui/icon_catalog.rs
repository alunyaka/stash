//! Stable keys for the Phosphor glyphs already embedded in the interface.
//! Library files store the key, never the codepoint or the position in this list.
use egui_phosphor::regular as p;

pub(super) struct Symbol {
    pub id: &'static str,
    pub glyph: &'static str,
    pub label: &'static str,
    keywords: &'static str,
}

impl Symbol {
    /// The picker trims and lowercases its query once, before filtering.
    pub fn matches(&self, query: &str) -> bool {
        self.id.contains(query)
            || self.keywords.contains(query)
            || self.label.to_lowercase().contains(query)
    }
}

pub(super) fn by_id(id: &str) -> Option<&'static Symbol> {
    SYMBOLS.iter().find(|symbol| symbol.id == id)
}

const fn icon(
    id: &'static str,
    glyph: &'static str,
    label: &'static str,
    keywords: &'static str,
) -> Symbol {
    Symbol {
        id,
        glyph,
        label,
        keywords,
    }
}

#[rustfmt::skip]
pub(super) static SYMBOLS: &[Symbol] = &[
    // Frequent tags
    icon("star", p::STAR, "Звезда", "важное избранное favorite important"),
    icon("heart", p::HEART, "Сердце", "любимое личное love favorite"),
    icon("briefcase", p::BRIEFCASE, "Работа", "портфель офис проекты work job business"),
    icon("code", p::CODE, "Код", "разработка сниппеты программирование dev snippets"),
    icon("bug", p::BUG, "Ошибка", "баги ошибки отладка issue debug error"),
    icon("terminal", p::TERMINAL_WINDOW, "Терминал", "консоль команды скрипты shell cli cmd"),
    icon("camera", p::CAMERA, "Камера", "фото снимки photo screenshot"),
    icon("bookmark", p::BOOKMARK_SIMPLE, "Закладка", "сохранённое ссылки позже saved later"),
    icon("house", p::HOUSE, "Дом", "домашнее личное семья home family"),
    icon("book", p::BOOK_OPEN, "Книга", "книги чтение учеба учёба read study"),

    // Planning
    icon("idea", p::LIGHTBULB, "Идея", "идеи лампочка мысли lightbulb thoughts"),
    icon("tasks", p::LIST_CHECKS, "Задачи", "список дела чеклист todo checklist"),
    icon("done", p::CHECK_CIRCLE, "Готово", "выполнено галочка check complete"),
    icon("calendar", p::CALENDAR_BLANK, "Календарь", "даты планы расписание date schedule"),
    icon("clock", p::CLOCK, "Часы", "время сегодня time today"),
    icon("bell", p::BELL, "Напоминание", "звонок уведомления reminder alert"),
    icon("pin", p::PUSH_PIN, "Булавка", "закрепить важное кнопка important"),
    icon("flag", p::FLAG, "Флаг", "метка приоритет priority"),
    icon("target", p::TARGET, "Цель", "планы мишень цели goal plan"),
    icon("rocket", p::ROCKET_LAUNCH, "Ракета", "запуск проект релиз launch release project"),

    // Quick captures
    icon("screenshot", p::SCAN, "Скриншот", "снимок экрана скриншоты скрины захват capture screen"),
    icon("image", p::IMAGE, "Изображение", "картинки фото галерея photo picture"),
    icon("log", p::FILE_TEXT, "Журнал", "логи файлы текст logs file text"),
    icon("snippet", p::BRACKETS_CURLY, "Фрагмент кода", "сниппеты скобки json code script"),
    icon("note", p::NOTE_PENCIL, "Заметка", "заметки записи черновики memo draft"),
    icon("notebook", p::NOTEBOOK, "Блокнот", "дневник записи конспекты journal diary"),
    icon("clipboard", p::CLIPBOARD_TEXT, "Буфер обмена", "копия вставка copy paste"),
    icon("link", p::LINK, "Ссылка", "ссылки закладки сайт url web bookmark"),
    icon("paperclip", p::PAPERCLIP, "Скрепка", "вложения файлы attachment file"),
    icon("inbox", p::TRAY, "Входящие", "временное разобрать лоток incoming tray"),

    // Development
    icon("server", p::HARD_DRIVES, "Сервер", "серверы хостинг диски hosting backend"),
    icon("database", p::DATABASE, "База данных", "бд данные хранилище db sql data"),
    icon("git-branch", p::GIT_BRANCH, "Ветка Git", "код репозиторий версии repository vcs"),
    icon("test", p::FLASK, "Тесты", "колба эксперименты лаборатория qa lab science"),
    icon("settings", p::GEAR_SIX, "Настройки", "шестерёнка конфиг параметры config gear"),
    icon("tools", p::WRENCH, "Инструменты", "ключ ремонт утилиты wrench fixes"),
    icon("cpu", p::CPU, "Процессор", "чип железо техника hardware chip"),
    icon("robot", p::ROBOT, "Робот", "бот ии нейросети автоматизация ai bot automation"),
    icon("cube", p::CUBE, "Куб", "модуль контейнер 3d module docker"),
    icon("network", p::TREE_STRUCTURE, "Структура", "схемы дерево сеть hierarchy diagram"),

    // Devices and web
    icon("desktop", p::DESKTOP, "Компьютер", "пк монитор экран pc monitor screen"),
    icon("laptop", p::LAPTOP, "Ноутбук", "компьютер техника computer"),
    icon("mobile", p::DEVICE_MOBILE, "Смартфон", "телефон мобильный phone ios android"),
    icon("keyboard", p::KEYBOARD, "Клавиатура", "клавиши горячие сочетания hotkeys shortcuts"),
    icon("globe", p::GLOBE, "Интернет", "сеть сайты веб мир internet web world"),
    icon("browser", p::BROWSER, "Браузер", "сайт вкладки окно web window tab"),
    icon("cloud", p::CLOUD, "Облако", "хранилище сервер синхронизация storage sync"),
    icon("wifi", p::WIFI_HIGH, "Wi-Fi", "сеть интернет связь network wireless"),
    icon("shield", p::SHIELD_CHECK, "Защита", "безопасность проверка security safety"),
    icon("lock", p::LOCK, "Замок", "личное закрыто секреты private secret"),

    // Files and reference
    icon("folder", p::FOLDER, "Папка", "каталог файлы директория directory files"),
    icon("files", p::FILES, "Документы", "файлы бумаги documents papers"),
    icon("archive", p::ARCHIVE, "Архив", "коробка хранение zip backup box"),
    icon("download", p::DOWNLOAD_SIMPLE, "Загрузки", "скачать файлы save files"),
    icon("search", p::MAGNIFYING_GLASS, "Поиск", "исследования лупа find research"),
    icon("article", p::ARTICLE, "Статья", "новости статьи чтение blog news reading"),
    icon("books", p::BOOKS, "Библиотека", "книги документация справочник library docs"),
    icon("study", p::GRADUATION_CAP, "Учёба", "учеба обучение курсы школа education school"),
    icon("pencil", p::PENCIL_SIMPLE, "Карандаш", "текст правки черновики edit write"),
    icon("tag", p::TAG, "Метка", "тег ярлык категория label category"),

    // Work and collaboration
    icon("office", p::BUILDINGS, "Офис", "работа компания город buildings work city"),
    icon("team", p::USERS_THREE, "Команда", "коллеги встречи группа люди users meeting"),
    icon("contacts", p::ADDRESS_BOOK, "Контакты", "адреса клиенты люди clients address"),
    icon("chat", p::CHAT_CIRCLE_DOTS, "Переписка", "чат сообщения обсуждения messages talk"),
    icon("mail", p::ENVELOPE, "Почта", "конверт письма email letter"),
    icon("phone", p::PHONE, "Звонок", "телефон связь call"),
    icon("meeting", p::VIDEO_CONFERENCE, "Встреча", "созвон конференция видео video call"),
    icon("presentation", p::PRESENTATION_CHART, "Презентация", "доклад отчёт отчет slides report"),
    icon("chart", p::CHART_LINE_UP, "График", "замеры статистика аналитика stats analytics"),
    icon("table", p::TABLE, "Таблица", "данные отчёт отчет excel csv spreadsheet"),

    // Money and purchases
    icon("wallet", p::WALLET, "Кошелёк", "деньги бюджет финансы кошелек money budget"),
    icon("bank", p::BANK, "Банк", "счета финансы деньги finance accounts"),
    icon("card", p::CREDIT_CARD, "Карта", "оплата платежи деньги credit payments"),
    icon("coins", p::COINS, "Монеты", "деньги накопления сбережения money savings"),
    icon("receipt", p::RECEIPT, "Чек", "счета расходы платежи invoice expenses"),
    icon("cart", p::SHOPPING_CART, "Покупки", "корзина магазин список shopping store"),
    icon("package", p::PACKAGE, "Посылка", "заказы коробка доставка box orders delivery"),
    icon("gift", p::GIFT, "Подарок", "подарки праздник present holiday"),
    icon("ticket", p::TICKET, "Билет", "билеты события концерт events concert"),
    icon("key", p::KEY, "Ключ", "доступ лицензии безопасность access license"),

    // Personal
    icon("user", p::USER_CIRCLE, "Личное", "профиль человек я personal profile"),
    icon("family", p::USERS, "Семья", "люди друзья близкие people friends"),
    icon("pet", p::PAW_PRINT, "Питомцы", "животные лапа кот собака cat dog paw"),
    icon("cake", p::CAKE, "Торт", "день рождения праздник birthday party"),
    icon("coffee", p::COFFEE, "Кофе", "чай кафе кружка перерыв tea cafe break"),
    icon("food", p::FORK_KNIFE, "Еда", "рецепты кухня ресторан recipes kitchen"),
    icon("health", p::HEARTBEAT, "Здоровье", "пульс сердце фитнес pulse fitness"),
    icon("medicine", p::FIRST_AID_KIT, "Аптечка", "здоровье лекарства врач medical aid"),
    icon("brain", p::BRAIN, "Мозг", "мысли знания психология mind ideas"),
    icon("smile", p::SMILEY, "Улыбка", "настроение юмор смешное mood fun"),

    // Travel and nature
    icon("map-pin", p::MAP_PIN, "Место", "адрес локация места location places"),
    icon("map", p::MAP_TRIFOLD, "Карта местности", "маршруты путешествия route travel"),
    icon("plane", p::AIRPLANE_TILT, "Самолёт", "самолет рейс путешествия flight travel"),
    icon("train", p::TRAIN, "Поезд", "транспорт дорога rail transport"),
    icon("car", p::CAR, "Машина", "автомобиль транспорт поездки auto road"),
    icon("bicycle", p::BICYCLE, "Велосипед", "спорт поездки вело bike cycling"),
    icon("travel", p::SUITCASE, "Чемодан", "путешествия отпуск поездки trip vacation"),
    icon("mountains", p::MOUNTAINS, "Горы", "поход природа туризм hiking outdoors"),
    icon("tree", p::TREE_EVERGREEN, "Дерево", "лес природа ёлка елка forest nature"),
    icon("leaf", p::LEAF, "Лист", "растения сад природа garden plant nature"),

    // Hobbies and media
    icon("music", p::MUSIC_NOTES, "Музыка", "ноты песни аудио songs audio"),
    icon("headphones", p::HEADPHONES, "Наушники", "аудио подкасты звук music podcast"),
    icon("microphone", p::MICROPHONE, "Микрофон", "голос аудио запись voice recording"),
    icon("film", p::FILM_SLATE, "Кино", "фильмы видео сериалы movie video"),
    icon("games", p::GAME_CONTROLLER, "Игры", "геймпад развлечения gaming controller"),
    icon("puzzle", p::PUZZLE_PIECE, "Пазл", "игры загадки головоломки game"),
    icon("palette", p::PALETTE, "Палитра", "цвета дизайн рисование искусство color design art"),
    icon("pen", p::PEN_NIB, "Перо", "графика дизайн текст vector design writing"),
    icon("sport", p::BARBELL, "Спорт", "тренировки фитнес зал gym fitness"),
    icon("trophy", p::TROPHY, "Кубок", "награды победы достижения award success"),

    // Symbols
    icon("fire", p::FIRE, "Огонь", "срочно горячее важно hot urgent"),
    icon("lightning", p::LIGHTNING, "Молния", "быстро энергия срочно energy fast"),
    icon("sparkle", p::SPARKLE, "Искра", "звёзды магия вдохновение magic inspiration"),
    icon("sun", p::SUN, "Солнце", "день свет погода day weather"),
    icon("moon", p::MOON_STARS, "Луна", "ночь сон звёзды night sleep"),
    icon("hourglass", p::HOURGLASS, "Песочные часы", "позже ожидание время later pending"),
    icon("repeat", p::REPEAT, "Повтор", "цикл привычки регулярно loop habits"),
    icon("info", p::INFO, "Информация", "справка инструкция помощь guide help"),
    icon("question", p::QUESTION, "Вопрос", "вопросы помощь идеи help faq"),
    icon("warning", p::WARNING, "Внимание", "предупреждение важно ошибка danger alert"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_icon_has_a_unique_key_and_glyph() {
        let mut ids = HashSet::new();
        let mut glyphs = HashSet::new();
        for symbol in SYMBOLS {
            assert!(ids.insert(symbol.id), "duplicate key {}", symbol.id);
            assert!(glyphs.insert(symbol.glyph), "duplicate glyph {}", symbol.id);
            assert_eq!(by_id(symbol.id).unwrap().glyph, symbol.glyph);
        }
        assert!(by_id("unknown").is_none());
    }

    #[test]
    fn search_includes_labels_ids_and_bilingual_synonyms() {
        for (query, id) in [
            ("работа", "briefcase"),
            ("сервер", "server"),
            ("код", "code"),
            ("фото", "camera"),
            ("логи", "log"),
            ("скрин", "screenshot"),
            ("screenshot", "screenshot"),
            ("home", "house"),
        ] {
            assert!(by_id(id).unwrap().matches(query), "{query}");
        }
    }
}
