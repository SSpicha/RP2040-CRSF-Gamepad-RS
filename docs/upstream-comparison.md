# Порівняння: Rust-форк vs upstream C++ на одному RP2040

Обидві прошивки по черзі прошивались на ту саму Pico з тим самим CH340 (COM12, 420000 8N1) і перевірялись однаковим набором CRSF-кадрів, HID-репортів і CLI-команд (`tools/compare_upstream.py`).

- Rust-форк: коміт `6b489cc`, UF2 182 272 Б (SHA256 `F62753B3…`), `1209:0001`, протокол `0.2.0-fork`.
- Upstream C++: `SSpicha/RP2040-CRSF-to-USB-Gamepad` `9a772de` (`git describe`: `v4.1.0-beta-9-g9a772de`; команда `version` відповідає `Betaflight / RP2040-CRSF-Bridge 4.0.0`); прошито `release/firmware.uf2` (273 920 Б, SHA256 `FCD010D9…`), фактично енумерується як `239a:cafe`, протокол `1.0`. Джерело з цього ж коміту, зібране PlatformIO (`yd_rp2040`, UF2 279 552 Б, SHA256 `9F5D5B39…`), дає ті самі USB VID/PID: заявлений у `platformio.ini` спуфінг `045E:028E` не застосувався (обидва артефакти енумеруються як `239a:cafe`).

## 1. Ідентичність USB / CLI

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| USB VID:PID | 1209:0001 | 239a:cafe |
| HID raw len / Report ID | 17 / 0 | 17 / 1 |
| `app get proto` | {"type": "proto", "version": "0.2.0-fork"} | {"type": "proto", "version": "1.0"} |
| `version` | Betaflight / RP2040-CRSF-RS (fork) 0.2.0 | Betaflight / RP2040-CRSF-Bridge 4.0.0 |
| `status` (текстова команда) | JSON (як `app get status`) | Link: YES, Rate: 0 Hz, Smoothing: OFF, Cutoff: 50.0 Hz |
| `app get status` core (після нормалізації) | {"proto": "0.2.0-fork", "link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4} | {"proto": "1.0", "link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4} |
| Ключі `app get status` | 11: `cutoff_hz`, `deadband`, `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`, `last_packet_age_ms`, `link_active`, `packets`, `proto`, `smoothing`, `type` | 24: `cutoff_hz`, `deadband`, `last_packet_age_ms`, `link_active`, `link_quality_pct`, `loop0_hz`, `loop1_hz`, `mem_free`, `mode`, `packet_rate_hz`, `process_avg_us`, `process_max_us`, `process_p95_us`, `proto`, `rf_lq_pct`, `rf_stats_age_ms`, `rf_stats_valid`, `rf_uplink_rssi_dbm`, `rf_uplink_snr_db`, `smoothing`, `transport_max_buffered`, `transport_overflow`, `type`, `uptime_ms` |
| `app get config` | JSON (v2, magic+CRC32, seq) | немає (порожня відповідь) |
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
| `app set defaults` | {"type":"error","msg":"bad set command"} | {"type":"ack","set":"defaults"} |
| `app get config` | [JSON, 823 симв.] | (порожньо) |

Пояснення до проб (перевірено за кодом обох прошивок):

- **Upstream**: `set smoothing on|off` і `set cutoff <hz>` — робочі legacy-команди. `set cutoff` приймає будь-яке число > 0 без верхньої межі (тому `set cutoff 2000` відповів `Cutoff: 2000.0 Hz`), `set cutoff 0` відхиляє без відповіді. Невідомі команди (`app set smoothing 0`, `app set cutoff 0`, `app set deadband 7`, `app get config`) просто ігнорує — порожня відповідь. `app set defaults` існує і одразу зберігає мапу в EEPROM.
- **Форк**: `app set smoothing|cutoff|deadband ...` — JSON API з валідацією (`cutoff` лише 0.1..=1000, інакше `{"type":"error","msg":"bad cutoff"}`); `app set defaults` немає (є `app reset` + `app save`); `app get config` повертає повний конфіг v2. `set cutoff 2000` відхиляється, `set cutoff 0` — JSON-помилка.
- **Форматування CLI**: upstream друкує `# ` після кожної обробленої команди та закінчує рядки LF; форк — без промпту, CRLF. У таблицях вище промпт і переклади рядків нормалізовані. Legacy-команда `status` у форку повертає JSON, в upstream — короткий текст.

## 2. Потік HID-репортів (нейтральний CRSF 150 Гц)

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| Host rate, Гц | 1002.0 | 991.3 |
| Інтервал p50 / p95 / max, мс | 0.0 / 15.0 / 16.0 | 0.0 / 15.0 / 16.0 |
| Пропусків >2 мс за 1.5 с | 96 | 96 |
| Метрики пристрою в status | {"hid_hz": 1000, "hid_jitter_max_us": 1280, "hid_missed_ticks": 0} | {"loop0_hz": 2568, "loop1_hz": 1602, "process_avg_us": 13, "process_max_us": 35} |

Примітка: Windows доставляє HID-репорти обом прошивкам пачками (у Python-читачі `ReadFile` p50 = 0 мс, p95 = 15 мс, ~96 інтервалів > 2 мс за 1.5 с — і для форку, і для upstream), тому host-замір не показує різниці в каденції. На пристрої форк тримає рівно `hid_hz=1000`, `hid_jitter_max_us≈1.0–1.3 мс`, `hid_missed_ticks=0` (у знімку одразу після `app save` був один сплеск ~20 мс на стирання флеш-сектора — у сталому режимі його немає). Upstream не має фіксованого HID-тіку: шле репорти з циклу (`loop0_hz≈2400–2600`, `loop1_hz≈1550–1600`) і лише поки лінк активний.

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
| `status.last_packet_age_ms` | 763 | 501 |
| Затримка першого репорту після відновлення, мс | 0.0 | 15.0 |
| Осі після відновлення | [32767, 0, 0, 0, 0, 0] | [32767, 0, 0, 0, 0, 0] |

**Висновок:** форк безперервно шле валідний failsafe-репорт `[0,0,-32767,0,0,0]` на 1 кГц; upstream під час failsafe взагалі не шле HID-репортів, тож хост залишається з останніми отриманими осями (у тесті X=32767). `resume_first_report_ms`: форк — 0.0 мс (потік не зупинявся, активний репорт приходить на наступному тіку 1 кГц), upstream — 15.0 мс (перший новий репорт після появи кадрів, включно із затримкою доставки HID на хост).

## 5. PT1 smoothing (cutoff 5 Гц)

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| `set cutoff 5` | Cutoff: 5.0 Hz | Cutoff: 5.0 Hz |
| `set smoothing on` | Smoothing: ON | Smoothing: ON |
| status smoothing / cutoff | {"smoothing": true, "cutoff_hz": 5.0} | {"smoothing": true, "cutoff_hz": 5.0} |
| Крок угору: проміжних / унікальних значень | 22 / 22 | 22 / 21 |
| Крок угору: монотонно | True | True |
| Крок униз: унікальних / монотонно | 22 / True | 22 / True |
| Усталене значення (вгору / вниз) | 32766 / -32766 | 32766 / -32766 |

Значення X під час кроку 992→1811 (мс від зміни каналу; теорія — ідеальний PT1 5 Гц):

| t, мс | теорія | Rust fork | Upstream C++ |
|---|---|---|---|
| 50 | 25955.0 | 19407 | 19793 |
| 100 | 31351.0 | 29740 | 29574 |
| 150 | 32473.0 | 32322 | 32336 |
| 200 | 32706.0 | 32666 | 32666 |
| 300 | 32764.0 | 32761 | 32761 |

Крок униз 992→172:

| t, мс | Rust fork | Upstream C++ |
|---|---|---|
| 50 | -20209 | -25287 |
| 100 | -29740 | -31042 |
| 150 | -32322 | -32519 |
| 200 | -32666 | -32710 |
| 300 | -32761 | -32763 |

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
| X на 50 мс після reboot (крок 992→1811) | 26525 | 26835 |
| X усталене після reboot | 32766 | 32766 |
| Після скидання налаштувань | {"smoothing": false, "cutoff_hz": 50.0} | {"smoothing": false, "cutoff_hz": 50.0} |

## 6. `serialpassthrough` (420000 бод)

| Параметр | Rust fork | Upstream C++ |
|---|---|---|
| Відповідь | Entering Passthrough mode... | Entering Passthrough mode... |
| UART→CDC 8-біт точність | True [65, 65] | True [65, 65] |
| CDC→UART 8-біт точність | True [65, 65] | True [65, 65] |
| HID rate під час passthrough, Гц | 1037.3 | 0.0 |
| Осі HID під час passthrough | [0, 0, -32767, 0, 0, 0] | [0, 0, 0, 0, 0, 0] |
| Маркер дійшов до CDC | True | True |
| Idle watchdog: зникнення COM, с | 5.05 | 5.05 |
| Status після reboot | {"link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4, "proto": "0.2.0-fork"} | {"link_active": true, "smoothing": false, "cutoff_hz": 50.0, "deadband": 4, "proto": "1.0"} |
| Осі HID після reboot | [0, 0, 0, 0, 0, 0] | [0, 0, 0, 0, 0, 0] |

**Висновок:** сирі дані в обидва боки проходять байт-в-байт (65/65 байт), відповідь на `serialpassthrough 420000` однакова, watchdog ~5 с спрацьовує в обох. Під час passthrough форк, як і раніше, шле failsafe-HID на 1 кГц; upstream призупиняє HID-потік (0 репортів/с, хост бачить останній стан).

Відмінності (перевірено за кодом): upstream перевіряє watchdog лише після першого переданого байта (`lastData != 0`), форк — так само (5 с після трафіку); upstream `serialpassthrough` не валідує baud (`toInt()`), форк перевіряє діапазон 1200..4000000 і повертає JSON-помилку для некоректного значення. Форк також виходить із passthrough за DTR-drop/закриттям CDC; в upstream такого виходу немає.

## 7. Головні відмінності та прогалини сумісності

**Свідомі/виміряні відмінності:**

- **USB**: форк — `1209:0001`, HID Report ID 0; upstream — `239a:cafe`, Report ID 1. Сирі HID-репорти обох — 17 байт (байт ID + 6×i16 осей + 32 біти кнопок), тобто корисне навантаження однакове.
- **Failsafe/passthrough HID**: форк завжди стрімить 1 кГц із валідним failsafe `[0,0,-32767,0,0,0]`; upstream у failsafe та passthrough не надсилає HID-репортів, тож хост бачить останні отримані осі (у тесті X=32767 залишався «залиплим»).
- **Smoothing у failsafe**: форк скидає фільтр до failsafe-осей (відновлення з 0); upstream заморожує стан на 32767 і після відновлення плавно переходить зі старого значення.
- **HID-каденція**: форк — фіксований тік 1 кГц (`hid_hz=1000`, `hid_jitter_max_us≈1.3`, `hid_missed_ticks=0`); upstream — вільний цикл `loop0_hz≈2400–2600` і репорти лише при активному лінку (без метрик HID-тіку).
- **Конфіг**: форк має `app get config` (v2, magic+CRC32, 2 слоти по 4 КіБ, ручний `app save`, `app reset`); upstream зберігає EEPROM (512 Б) автоматично після кожної зміни, `app get config`/`app save`/`app reset` немає, при невалідному EEPROM одразу пише factory defaults. Форк валідує `cutoff` 0.1..=1000 Гц і `deadband` 0..=1000; upstream приймає `set cutoff 2000` і мовчки ігнорує невідомі команди.
- **CLI-форматування**: upstream — промпт `# `, LF; fork — без промпту, CRLF, JSON-помилки на невідомі команди. Legacy `status` у форку — JSON.
- **LED**: обидва використовують GP16 WS2812, GRB, brightness 40, ті самі кольори (orange passthrough 150 мс, red failsafe 500 мс, green active, cyan active+smoothing); upstream оновлює LED кожен цикл, форк — на зміну стану. Візуальне порівняння LED у цьому прогоні не автоматизоване.

**Прогалини сумісності форку (ще не реалізовано; перевірено за кодом upstream, не в цьому прогоні):**

- `app sub telemetry <ms>` / `app unsub` — push-стрім JSON-статусу/телеметрії періодично (50..2000 мс); у форку `app get telemetry` — лише аліас `app get status` без підписки.
- Розширений статус upstream: `mode`, `uptime_ms`, `packet_rate_hz`, `link_quality_pct`, `rf_lq_pct`, `rf_uplink_rssi_dbm`, `rf_uplink_snr_db`, `rf_stats_age_ms`, `rf_stats_valid`, `loop0_hz`, `loop1_hz`, `process_avg_us`, `process_max_us`, `process_p95_us`, `transport_max_buffered`, `transport_overflow`, `mem_free`; у форку натомість `packets`, `hid_hz`, `hid_jitter_max_us`, `hid_missed_ticks`.
- `app set map <json>` — масове завантаження мапи; у форку лише покрокові `app set axis <idx> ch|min|max|invert <v>` / `app set button <idx> ch|th <v>` (синтаксис відрізняється від upstream `app set axis <idx> <ch>` / `app set button <idx> <ch> <th>`).
- `app set defaults` (у форку — `app reset` без автозбереження) та `exit` як синонім `reboot` (у форку `exit` повертає `{"type":"error","msg":"not_in_fork"}`).
- Betaflight-сумісні `get ...` команди (upstream відповідає `OK` або `serialrx_provider = CRSF`; форк повертає JSON `unknown`), а також профілі/expo/rates і телеметрія з реального приймача.

**Умови тесту:** обидві прошивки по черзі на одній Pico; CRSF-симулятор через CH340 (COM12), реальний приймач під час порівняння не був під'єднаний (не можна одночасно подавати TX адаптера на GP1). Попередній білд форку підтверджено з реальним CRSF-приймачем; порівняння з upstream виконано на симуляторі. Upstream-проєкт належить автору форку (підтверджено власником проєкту), окрема ліцензія не потрібна — див. `NOTICE.md`.

