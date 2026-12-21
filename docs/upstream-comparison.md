# Порівняння: Rust-форк vs upstream C++ на одному RP2040

Обидві прошивки по черзі прошивались на ту саму Pico з тим самим CH340 (COM12, 420000 8N1) і перевірялись однаковим набором CRSF-кадрів, HID-репортів і CLI-команд (`tools/compare_upstream.py`).

- Rust-форк: коміт `403ad70`, UF2 215 040 Б (SHA256 `079D434E…`), `1209:0001`, протокол `0.2.0-fork`.
- Upstream C++: `SSpicha/RP2040-CRSF-to-USB-Gamepad` `9a772de` (`git describe`: `v4.1.0-beta-9-g9a772de`; команда `version` відповідає `Betaflight / RP2040-CRSF-Bridge 4.0.0`); прошито `release/firmware.uf2` (273 920 Б, SHA256 `FCD010D9…`), фактично енумерується як `239a:cafe`, протокол `1.0`. Джерело з цього ж коміту, зібране PlatformIO (`yd_rp2040`, UF2 279 552 Б, SHA256 `9F5D5B39…`), дає ті самі USB VID/PID: заявлений у `platformio.ini` спуфінг `045E:028E` не застосувався (обидва артефакти енумеруються як `239a:cafe`).

Дані форку оновлено на коміті `403ad70` (поточний білд, локальний UF2 215 040 Б, SHA256 `079D434E…`; порівняльний прогін форку перезнято на цьому білді); upstream-вимірювання без змін — прошивка й артефакт ті самі, що й у попередньому прогоні.

## 1. Ідентичність USB / CLI

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| USB VID:PID | 1209:0001 | 239a:cafe |
| HID raw len / Report ID | 17 / 0 | 17 / 1 |
| `app get proto` | {"type": "proto", "version": "0.2.0-fork"} | {"type": "proto", "version": "1.0"} |
| `version` | Betaflight / RP2040-CRSF-RS (fork) 0.2.0 | Betaflight / RP2040-CRSF-Bridge 4.0.0 |
| `status` (текстова команда) | JSON (як `app get status`) | Link: YES, Rate: 0 Hz, Smoothing: OFF, Cutoff: 50.0 Hz |
| `app get status` core (після нормалізації) | {"proto": "0.2.0-fork", "link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4} | {"proto": "1.0", "link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4} |
| Ключі `app get status` | 37: `button_hysteresis`, `cutoff_hz`, `deadband`, `expo0`, `expo1`, `failsafe_hold`, `failsafe_ms`, `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`, `last_packet_age_ms`, `link_active`, `link_quality_pct`, `loop0_hz`, `loop1_hz`, `mem_free`, `mode`, `packet_rate_hz`, `packets`, `process_avg_us`, `process_max_us`, `process_p95_us`, `profile`, `profile_active`, `profile_ch`, `profile_th`, `proto`, `rf_lq_pct`, `rf_stats_age_ms`, `rf_stats_valid`, `rf_uplink_rssi_dbm`, `rf_uplink_snr_db`, `smoothing`, `transport_max_buffered`, `transport_overflow`, `type`, `uptime_ms` | 24: `cutoff_hz`, `deadband`, `last_packet_age_ms`, `link_active`, `link_quality_pct`, `loop0_hz`, `loop1_hz`, `mem_free`, `mode`, `packet_rate_hz`, `process_avg_us`, `process_max_us`, `process_p95_us`, `proto`, `rf_lq_pct`, `rf_stats_age_ms`, `rf_stats_valid`, `rf_uplink_rssi_dbm`, `rf_uplink_snr_db`, `smoothing`, `transport_max_buffered`, `transport_overflow`, `type`, `uptime_ms` |
| `app get config` | JSON (v4, magic+CRC32, seq) | немає (порожня відповідь) |
| `app get map` (default) | збігається: 6 осей (CH1..CH6, 172..1811, без інверсії) + 16 кнопок (CH7..CH16, далі повтор CH7..CH12), поріг 1500 | збігається: 6 осей (CH1..CH6, 172..1811, без інверсії) + 16 кнопок (CH7..CH16, далі повтор CH7..CH12), поріг 1500 |
| `app get channels` echo | True ([800, 817, 834, 851, 868, 885, 902, 919, 936, 953, 970, 987, 1004, 1021, 1038, 1055]) | True ([800, 817, 834, 851, 868, 885, 902, 919, 936, 953, 970, 987, 1004, 1021, 1038, 1055]) |

Відповіді на невідомі/некоректні команди (сирі рядки; `#` — лише промпт upstream):

| Команда | Rust fork | Upstream C++ |
|---|---|---|
| `app set smoothing 0` | {"type":"ok"} | (порожньо) |
| `app set cutoff 0` | {"type":"error","msg":"bad cutoff"} | (порожньо) |
| `set cutoff 0` | {"type":"error","msg":"bad cutoff"} | (порожньо) |
| `set cutoff 2000` | {"type":"error","msg":"bad cutoff"} | Cutoff: 2000.0 Hz |
| `app set deadband 7` | {"type":"ok"} | (порожньо) |
| `app set defaults` | {"type":"ack","set":"defaults"} | {"type":"ack","set":"defaults"} |
| `app get config` | [JSON, 976 симв.] | (порожньо) |

Пояснення до проб (перевірено за кодом обох прошивок):

- **Upstream**: `set smoothing on|off` і `set cutoff <hz>` — робочі legacy-команди. `set cutoff` приймає будь-яке число > 0 без верхньої межі (тому `set cutoff 2000` відповів `Cutoff: 2000.0 Hz`), `set cutoff 0` відхиляє без відповіді. Невідомі команди (`app set smoothing 0`, `app set cutoff 0`, `app set deadband 7`, `app get config`) просто ігнорує — порожня відповідь. `app set defaults` існує і одразу зберігає мапу в EEPROM.
- **Форк**: `app set smoothing|cutoff|deadband ...` — власний JSON API з валідацією (`cutoff` лише 0.1..=1000, інакше `{"type":"error","msg":"bad cutoff"}`), відповідає `{"type":"ok"}` і зберігається лише командою `app save`. `app set defaults` тепер підтримується в upstream-форматі: скидає мапу/кнопки/пороги (калібрування, deadband і smoothing не чіпає), одразу пише флеш і відповідає `{"type":"ack","set":"defaults"}`. `app get config` повертає повний конфіг v4 (`app reset` + `app save` — як і раніше, скидання всього конфігу). `set cutoff 0` і `set cutoff 2000` відхиляються JSON-помилкою.
- **Форматування CLI**: upstream друкує `# ` після кожної обробленої команди; форк промпту не друкує. JSON-відповіді в обох завершуються LF (у форку — зокрема відповіді на `app get ...`, `app sub`/`app unsub` і upstream-сумісні `app set ...`); legacy-текстові відповіді форку (`Smoothing:`, `Cutoff:`, `version`, `get ...`, `exit`) — CRLF. У таблицях вище промпт і переклади рядків нормалізовані. Legacy-команда `status` у форку повертає JSON, в upstream — короткий текст.

## 2. Потік HID-репортів (нейтральний CRSF 150 Гц)

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| Host rate, Гц | 1006.0 | 991.3 |
| Інтервал p50 / p95 / max, мс | 0.0 / 15.0 / 16.0 | 0.0 / 15.0 / 16.0 |
| Пропусків >2 мс за 1.5 с | 96 | 96 |
| Метрики пристрою в status | {"hid_hz": 1000, "hid_jitter_max_us": 1080, "hid_missed_ticks": 0, "loop0_hz": 1000, "loop1_hz": 153, "process_avg_us": 32, "process_max_us": 42} | {"loop0_hz": 2568, "loop1_hz": 1602, "process_avg_us": 13, "process_max_us": 35} |

Примітка: Windows доставляє HID-репорти обом прошивкам пачками (у Python-читачі `ReadFile` p50 = 0 мс, p95 = 15 мс, ~96 інтервалів > 2 мс за 1.5 с — і для форку, і для upstream), тому host-замір не показує різниці в каденції. На пристрої форк у сталому режимі тримає рівно `hid_hz=1000`, `hid_jitter_max_us≈1.0–1.3 мс`, `hid_missed_ticks=0`. У таблиці вище вікно метрик узяте після двох повних секунд після `app save`: конфіг тепер append-only лог, тож звичайне збереження лише програмує наступний слот без стирання сектора (сплеск ~8–9 мс і `hid_missed_ticks=1`); стирання 4 КіБ сектора трапляється лише раз на 32 збереження (~25 мс). `loop0_hz` форку ≈1000 (тік HID-задачі), `loop1_hz` — ітерації читання UART із даними, `process_*_us` — час snapshot + PT1 + побудова репорту. Upstream не має фіксованого HID-тіку: шле репорти з циклу (`loop0_hz≈2400–2600`, `loop1_hz≈1550–1600`) і лише поки лінк активний.

## 3. Мапінг, deadband, кнопки

| Перевірка | Rust fork | Upstream C++ |
|---|---|---|
| Нейтраль (axes, buttons) | {"axes": [0, 0, 0, 0, 0, 0], "buttons": 0} | {"axes": [0, 0, 0, 0, 0, 0], "buttons": 0} |
| 6 осей × (1811→+32767, 172→−32767) | 12/12 | 12/12 |
| Deadband/scaling (8 точок) | 8/8 | 8/8 |
| Кнопки (4 набори) | 4/4 | 4/4 |

| raw | expected | Rust fork X | Upstream X |
|---|---|---|---|
| 994 | 0 | 0 | 0 |
| 995 | 159 | 159 | 159 |
| 988 | 0 | 0 | 0 |
| 987 | -160 | -160 | -160 |
| 1401 | 16383 | 16383 | 16383 |
| 581 | -16403 | -16403 | -16403 |
| 0 | -32767 | -32767 | -32767 |
| 2047 | 32767 | 32767 | 32767 |

| Кнопки | expected mask | Rust fork | Upstream C++ |
|---|---|---|---|
| CH7=1500 (threshold, not pressed) | 0x0000 | 0x0000 | 0x0000 |
| CH7=1501 (pressed -> bits 0 and 10) | 0x0401 | 0x0401 | 0x0401 |
| CH16=1501 (bit 9 only) | 0x0200 | 0x0200 | 0x0200 |
| CH7..CH16=1501 (all 16 bits) | 0xffff | 0xffff | 0xffff |

Мапінг, deadband, масштабування та кнопки збігаються з upstream у всіх перевірених точках (включно з асиметрією навколо центру 992).

## 4. Failsafe (тиша >500 мс після повного відхилення X=32767)

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| Репортів за 250 мс тиші | 250 | 0 |
| Останні осі, які бачить хост | [0, 0, -32767, 0, 0, 0] | [32767, 0, 0, 0, 0, 0] |
| `status.link_active` у тиші | False | False |
| `status.last_packet_age_ms` | 501 | 501 |
| Затримка першого репорту після відновлення, мс | 0.0 | 15.0 |
| Осі після відновлення | [32767, 0, 0, 0, 0, 0] | [32767, 0, 0, 0, 0, 0] |

**Висновок:** форк безперервно шле валідний failsafe-репорт `[0,0,-32767,0,0,0]` на 1 кГц; upstream під час failsafe взагалі не шле HID-репортів, тож хост залишається з останніми отриманими осями (у тесті X=32767). `resume_first_report_ms`: форк — 0.0 мс (потік не зупинявся, активний репорт приходить на наступному тіку 1 кГц), upstream — 15.0 мс (перший новий репорт після появи кадрів, включно із затримкою доставки HID на хост).

## 5. PT1 smoothing (cutoff 5 Гц)

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| `set cutoff 5` | Cutoff: 5.0 Hz | Cutoff: 5.0 Hz |
| `set smoothing on` | Smoothing: ON | Smoothing: ON |
| status smoothing / cutoff | {"smoothing": true, "cutoff_hz": 5.0} | {"smoothing": true, "cutoff_hz": 5.0} |
| Крок угору: проміжних / унікальних значень | 22 / 21 | 22 / 21 |
| Крок угору: монотонно | True | True |
| Крок униз: унікальних / монотонно | 22 / True | 22 / True |
| Усталене значення (вгору / вниз) | 32766 / -32766 | 32766 / -32766 |

Значення X під час кроку 992→1811 (мс від зміни каналу; теорія — ідеальний PT1 5 Гц):

| t, мс | теорія | Rust fork | Upstream C++ |
|---|---|---|---|
| 50 | 25955.0 | 20961 | 19793 |
| 100 | 31351.0 | 30010 | 29574 |
| 150 | 32473.0 | 32361 | 32336 |
| 200 | 32706.0 | 32675 | 32666 |
| 300 | 32764.0 | 32761 | 32761 |

Крок униз 992→172:

| t, мс | Rust fork | Upstream C++ |
|---|---|---|
| 50 | -17645 | -25287 |
| 100 | -29341 | -31042 |
| 150 | -32247 | -32519 |
| 200 | -32649 | -32710 |
| 300 | -32760 | -32763 |

Примітка про час: `t = 0` — момент запису нового значення каналу в симулятор; наступний CRSF-кадр іде протягом ≤6.7 мс (150 Гц), плюс затримка USB/Windows-доставки HID і опитування HID у скрипті кожні 2 мс. Тому обидві криві відстають від ідеальної PT1-теорії на ~10–25 мс за абсолютним часом; на t ≥ 100 мс вони збігаються між собою в межах ~4% повної шкали, на t = 50 мс розкид більший (квантування доставки), але обидві монотонні і усталюються на ±32766 (як і очікувано для кроку 992→1811 та 992→172 з квантуванням).

Failsafe з увімкненим smoothing: X був 32767, під час тиші ціль змінено на нейтраль, потім лінк відновлено:

| t після відновлення, мс | Rust fork X | Upstream C++ X |
|---|---|---|
| 20 | 0 | 31768 |
| 50 | 0 | 12179 |
| 100 | 0 | 2783 |
| 200 | 0 | 99 |
| 300 | 0 | 4 |

| Failsafe-resume | Rust fork | Upstream C++ |
|---|---|---|
| Унікальних значень / монотонно вниз | 1 / True | 23 / True |

**Висновок:** динаміка PT1 під час звичайного кроку збігається між прошивками. Різниця у failsafe: форк скидає стан фільтра до failsafe-репорту (після відновлення X одразу 0 — цільова нейтраль), upstream заморожує стан на 32767 і після відновлення плавно сповзає з нього до нової цілі (23 унікальних значення).

Збереження налаштувань smoothing через перезавантаження:

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| До reboot (smoothing / cutoff) | {"smoothing": true, "cutoff_hz": 7.5} | {"smoothing": true, "cutoff_hz": 7.5} |
| Після reboot (smoothing / cutoff) | {"smoothing": true, "cutoff_hz": 7.5} | {"smoothing": true, "cutoff_hz": 7.5} |
| X на 50 мс після reboot (крок 992→1811) | 27806 | 26835 |
| X усталене після reboot | 32766 | 32766 |
| Після скидання налаштувань | {"smoothing": false, "cutoff_hz": 50.0} | {"smoothing": false, "cutoff_hz": 50.0} |

## 6. `serialpassthrough` (420000 бод)

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| Відповідь | Entering Passthrough mode... | Entering Passthrough mode... |
| UART→CDC 8-біт точність | True [65, 65] | True [65, 65] |
| CDC→UART 8-біт точність | True [65, 65] | True [65, 65] |
| HID rate під час passthrough, Гц | 1010.2 | 0.0 |
| Осі HID під час passthrough | [0, 0, -32767, 0, 0, 0] | [0, 0, 0, 0, 0, 0] |
| Маркер дійшов до CDC | True | True |
| Idle watchdog: reboot (HID стоп для форку / зникнення COM для upstream), с | 5.03 | 5.05 |
| Status після reboot | {"link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4, "proto": "0.2.0-fork"} | {"link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4, "proto": "1.0"} |
| Осі HID після reboot | [0, 0, 0, 0, 0, 0] | [0, 0, 0, 0, 0, 0] |

**Висновок:** сирі дані в обидва боки проходять байт-в-байт (65/65 байт), відповідь на `serialpassthrough 420000` однакова, watchdog ~5 с спрацьовує в обох. Під час passthrough форк, як і раніше, шле failsafe-HID на 1 кГц; upstream призупиняє HID-потік (0 репортів/с, хост бачить останній стан).

Відмінності (перевірено за кодом): upstream перевіряє watchdog лише після першого переданого байта (`lastData != 0`), форк — так само (5 с після трафіку); upstream `serialpassthrough` не валідує baud (`toInt()`), форк перевіряє діапазон 1200..4000000 і повертає JSON-помилку для некоректного значення. Форк також виходить із passthrough за DTR-drop/закриттям CDC; в upstream такого виходу немає.

## 7. Реалізована CLI-сумісність та залишкові відмінності

**Свідомі/виміряні відмінності, що залишились:**

- **USB**: форк — `1209:0001`, HID Report ID 0; upstream — `239a:cafe`, Report ID 1. Сирі HID-репорти обох — 17 байт (байт ID + 6×i16 осей + 32 біти кнопок), тобто корисне навантаження однакове.
- **Failsafe/passthrough HID**: форк завжди стрімить 1 кГц із валідним failsafe `[0,0,-32767,0,0,0]` (дефолт; `failsafe_hold=1` утримує останні осі/кнопки, якщо активний репорт уже був, а таймаут налаштовується 100..=5000 мс); upstream у failsafe та passthrough не надсилає HID-репортів, тож хост бачить останні отримані осі (у тесті X=32767 залишався «залиплим»).
- **Smoothing у failsafe**: форк скидає фільтр до failsafe-осей (відновлення з 0); upstream заморожує стан на 32767 і після відновлення плавно переходить зі старого значення.
- **HID-каденція**: форк — фіксований тік 1 кГц (`hid_hz=1000`, `hid_jitter_max_us≈1.3`, `hid_missed_ticks=0`); upstream — вільний цикл `loop0_hz≈2400–2600` і репорти лише при активному лінку (без метрик HID-тіку).
- **Конфіг**: форк має `app get config` (v4, 120-байтові записи magic+CRC32, два 4 КіБ сектори як append-only лог по 32 слоти: звичайне збереження лише програмує наступний слот без стирання, стирання старого сектора — раз на 32 збереження, пошкоджені/недописані записи пропускаються з відкатом до попереднього; записи v1/v2/v3 читаються з дефолтами нових полів), власні JSON-сетери з ручним `app save` (`smoothing`, `cutoff`, `deadband`, `failsafe`, `failsafe_hold`, `hysteresis`, `profile`, `profile_ch`, `profile_th`, `expo`) і `app reset` (повне скидання в RAM без автозбереження); upstream зберігає EEPROM (512 Б) автоматично після кожної зміни, `app get config`/`app save`/`app reset` немає, при невалідному EEPROM одразу пише factory defaults. Upstream-сумісні команди форку (`app set map`, `app set axis/button` у upstream-синтаксисі, `app set defaults`) теж одразу зберігаються у флеш; якщо запис у флеш не вдався, RAM відкочується і відповідь `{"type":"error","msg":"flash_write_failed"}`. Форк валідує `cutoff` 0.1..=1000 Гц і `deadband` 0..=1000; upstream приймає `set cutoff 2000` і мовчки ігнорує невідомі команди.
- **Failsafe, гістерезис кнопок, expo-профілі**: форк має налаштовуваний таймаут failsafe 100..=5000 мс (дефолт 500), опційний hold-last-output (`failsafe_hold`, дефолт off), гістерезис кнопок 0..=500 відліків (дефолт 0 — upstream-правило `raw > th`), два expo-профілі по 6 осей 0..=100% (`y = (1-e)·x + e·x³` після deadband; 0% — точна лінійна відповідність upstream) з ручним вибором або перемиканням RC-каналом вище порогу. Множників rate немає; дефолти зберігають виміряну вище поведінку (500 мс, без гістерезису, 0% expo).
- **1 кГц HID-тік**: у форку тік лише сигналізує найновіший репорт, а окрема задача пише його в USB IN, тож повільне опитування хоста не зсуває таймер; метрики `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks` показують фактичну каденцію.
- **CLI-форматування**: upstream друкує промпт `# `; форк — ні. JSON-відповіді в обох завершуються LF, legacy-текстові відповіді форку — CRLF; на невідому команду форк відповідає JSON-помилкою. Legacy `status` у форку повертає JSON (в upstream — текст `Link: ..., Rate: ..., Smoothing: ..., Cutoff: ...`).
- **LED**: обидва використовують GP16 WS2812, GRB, brightness 40, ті самі кольори (orange passthrough 150 мс, red failsafe 500 мс, green active, cyan active+smoothing); upstream оновлює LED кожен цикл, форк — на зміну стану. Візуальне порівняння LED у цьому прогоні не автоматизоване.

**Реалізовано станом на коміт `403ad70` (перевірено на пристрої: `tools/crsf_debug.py` — 240/240 перевірок; порівняльний прогін форку — `tools/compare_upstream.py run --target fork`):**

- `app sub telemetry <ms>` / `app unsub`: періодичний push `status` із 16 сирими каналами (`channels`), інтервал обмежується 50..2000 мс, відповіді `{"type":"ack","stream":"telemetry","interval_ms":N}` / `{"type":"ack","stream":"off"}`; після `app unsub` push припиняється. `app get telemetry` залишається аліасом `app get status`.
- Розширений `app get status`: 37 ключів — усі 24 ключі upstream companion-web (`proto`, `uptime_ms`, `mode`, `packet_rate_hz`, `link_quality_pct`, `rf_stats_valid`, `rf_lq_pct`, `rf_uplink_rssi_dbm`, `rf_uplink_snr_db`, `rf_stats_age_ms`, `loop0_hz`, `loop1_hz`, `process_avg_us`, `process_p95_us`, `process_max_us`, `transport_overflow`, `transport_max_buffered`, `mem_free` тощо) плюс форкові `packets`, `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`, `failsafe_ms`, `failsafe_hold`, `button_hysteresis`, `profile`, `profile_ch`, `profile_th`, `profile_active`, `expo0`, `expo1`. Формули `link_quality_pct` (свіжі RF-статистики <2 с: `LQ − age·0.02`, інакше `rate/2.5 − age·0.12`), `last_packet_age_ms = failsafe_ms + 1 = 501` (дефолт) при неактивному лінку та `rf_uplink_rssi_dbm = -uplink_rssi_1` збігаються з upstream. `mem_free` — вільна RAM до стека (у форку немає heap), `loop0_hz≈1000` (тік HID-задачі), `loop1_hz` — ітерації читання UART із даними, `process_*_us` — snapshot + PT1 + побудова HID-репорту; тому абсолютні значення цих метрик інші, ніж в upstream, але схема та сенс ті самі.
- Кадри CRSF LinkStatistics (0x14): RSSI/LQ/SNR тепер розбираються і потрапляють у `rf_*` поля статусу (дійсні 2 с після останнього кадру). Парсер CRSF замінено на власний у `crsf-core` (sync за адресами, довжина 2..62, CRC8 DVB-S2, `RcChannelsPacked` + `LinkStatistics`): `crsf` 2.0.1 `next_raw_packet` витягував 64 байти на кожен пакет замість `2+len`, тому в одному UART-читанні всі кадри після першого губились (LinkStatistics не розпарсились жодного разу, частина RC-кадрів також губилась).
- `app set map <json>`: плоский JSON (`a0..a5`, `b0..b15` обов'язкові; `t0..t15`=1500, `min0..5`=172, `max0..5`=1811, `inv0..5`=0 — опційні, невідомі ключі ігноруються) → `{"type":"ack","set":"map"}` + автозбереження. Форк додатково застосовує обмеження флеш-кодеку (`min < max`, `min/max` 0..=2047, пороги 900..=1900) і на помилку повертає `{"type":"error","msg":"bad_map_json"}`, не змінюючи конфіг. Рядок CLI розширено до 1024 байт, щоб вмістити компактну мапу companion (~530 байт); upstream v4.2.0+ теж має буфер 1024 байти й парсить ключі в будь-якому порядку (старіші збірки upstream обрізали рядок на 256 байтах).
- `app set axis <idx> <ch>` (2 аргументи) і `app set button <idx> <ch> <th>` (3 аргументи, поріг 900..=1900): відповіді `{"type":"ack","set":"axis"}` / `{"type":"ack","set":"button"}`, помилки `invalid_axis_or_channel` / `invalid_button_mapping` / `bad_format`; зміни одразу зберігаються. Власний синтаксис форку `app set axis <idx> ch|min|max|invert <v>` / `app set button <idx> ch|th <v>` також працює (розрізняється за ключовим словом поля): відповідь `{"type":"ok"}`, збереження — вручну `app save`.
- `app set defaults`: скидає мапу/кнопки/пороги (калібрування осей, deadband, smoothing/failsafe/гістерезис/expo-профілі не змінюються) → `{"type":"ack","set":"defaults"}` + автозбереження.
- Налаштовувані failsafe/гістерезис/expo-профілі (fork-native сетери; відповідь `{"type":"ok"}`, збереження через `app save`): `app set failsafe <100-5000>`, `app set failsafe_hold 0|1`, `app set hysteresis <0-500>`, `app set profile <0|1>`, `app set profile_ch <0-15|off>`, `app set profile_th <0-2047>`, `app set expo <profile> <axis> <0-100>`. Expo: `y = (1-e)·x + e·x³` після deadband (0% — біт-точний лінійний паритет), два профілі по 6 осей; Profile 2 активний, коли канал перемикача строго вище порогу, інакше ручний `profile`. Flash-запис v4 — 120 байт; v1/v2/v3 читаються з дефолтами нових полів.
- Лог-структурований флеш-конфіг: звичайне збереження — один page program у наступний слот (без стирання сектора), стирання сектора — раз на 32 збереження; недописаний або пошкоджений останній запис пропускається з відкатом до попереднього; upstream-сумісні мутації відкочують RAM при помилці флешу (`flash_write_failed`).
- `exit`: друкує `Rebooting...` і перезавантажує пристрій (як upstream); `reboot` / `app reboot` — JSON `{"type":"ok","rebooting":true}`.
- Betaflight-сумісні `get ...`: `serialrx_provider = CRSF`, якщо рядок містить `serialrx_provider`, інакше `OK`.

**Що лишається відмінним/нереалізованим:** множники rate (є лише expo), режими кнопок, XInput / спуфінг VID:PID (HID лишається `1209:0001`; XInput вимагав би Windows-специфічного дескриптора Xbox 360) і телеметрія з реального приймача (ELRS Configurator end-to-end на живому приймачі ще не перевірено); legacy `status` у форку — JSON; `version` форку — `Betaflight / RP2040-CRSF-RS (fork) 0.2.0`; власні JSON-сетери зберігаються лише через `app save`, а `set cutoff` обмежений 0.1..=1000 Гц; форк не друкує промпт `# `.

**Умови тесту:** обидві прошивки по черзі на одній Pico; CRSF-симулятор через CH340 (COM12), реальний приймач під час порівняння не був під'єднаний (не можна одночасно подавати TX адаптера на GP1). Попередній білд форку підтверджено з реальним CRSF-приймачем; порівняння з upstream виконано на симуляторі. Upstream-проєкт належить автору форку (підтверджено власником проєкту), окрема ліцензія не потрібна — див. `NOTICE.md`.

