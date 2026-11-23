# Research: Сравнение rsync с альтернативами — причины миграции

**Дата:** 2026-11-23
**Источники:** KB research/rsync-alternatives, community criticism report, benchmarks, technical analysis

---

## Сводка

Rsync доминировал как стандарт синхронизации файлов 25+ лет, но его **однопоточная архитектура дельты** (rolling checksum + md5/xxh128 на каждом блоке, на обеих сторонах) перестала отвечать современным требованиям. Сообщество мигрирует по четырём основным сценариям: (1) **«просто быстрее»** — rclone, tar+ssh, parallel rsync; (2) **«бесконечный масштаб»** — ZFS send, DRBD, блочная репликация; (3) **«WAN/петабайты»** — Globus, bbcp, FDT, Aspera; (4) **«безопасность»** — openrsync (OpenBSD). Каждая альтернатива решает свою часть проблем rsync, ни одна не закрывает все.

---

## 1. Сравнительная таблица

| Инструмент | Дельта | Паралл. | WAN | Безопасность | Мелкие файлы | Облако | ZFS/btrfs | Mindiff |
|-----------|--------|---------|-----|-------------|-------------|--------|-----------|---------|
| **rsync** | ✅ да | ❌ нет | ❌ слабо | ⚠️ 50+ CVE | ❌ stat-оверхед | ❌ нет | ❌ нет | — |
| **rclone** | ❌ нет | ✅ да | ✅ да | ✅ нет daemon | ✅ bounded | ✅ S3/B2/GD | ❌ нет | ⚠️ целые файлы |
| **tar+ssh** | ❌ нет | ❌ нет | ❌ нет | ✅ SSH | ✅ бандлы | ❌ нет | ❌ нет | ✅ простота |
| **GNU parallel rsync** | ✅ да | ✅ да | ❌ слабо | ⚠️ как rsync | ⚠️ делит дерево | ❌ нет | ❌ нет | ⚠️ сложен |
| **ZFS send** | ✅ блоки | ✅ да | ❌ zfs pipe | ✅ chroot | ✅ снапшоты | ❌ нет | ✅ ZFS | ✅ блоки |
| **DRBD** | ✅ блоки | ✅ да | ❌ latency | ✅ ядро | ✅ неважно | ❌ нет | ✅ любой | ✅ real-time |
| **Globus** | ⚠️ varies | ✅ да | ✅ tuned | ✅ managed | ⚠️ varies | ✅ да | ❌ нет | ✅ managed |
| **bbcp/FDT** | ❌ нет | ✅ потоков | ✅ WAN | ❌ нет | ❌ нет | ❌ нет | ❌ нет | ⚠️ narrow |
| **openrsync** | ✅ да | ❌ нет | ❌ | ✅ pledge+unveil | ❌ stat | ❌ нет | ❌ нет | ✅ совместим |
| **BorgBackup** | ✅ дедупл. | ✅ да | ❌ | ✅ шифр. | ✅ дедупл. | ❌ нет | ❌ нет | ❌ backup only |
| **Aspera/FASP** | ❌ нет | ✅ UDP | ✅ WAN | ❌ пропр. | ❌ нет | ❌ нет | ❌ нет | ❌ $$$ |

---

## 2. Детальное сравнение

### 2.1 rclone — главный конкурент для «просто быстрее»

**Идея:** целые файлы, много потоков (`--multi-thread-streams`, `--transfers`), без дельты.

**Бенчмарки (Jeff Geerling, 2025, 59 GB на 10GbE SMB):**
- rsync: 8 мин 17 с, ~123 MB/s, пик ~350 MB/s
- rclone sync --multi-thread-streams=32: 2 мин 15 с, ~1 GB/s (полная 10GbE)
- **Ускорение: 3.7×**

**Бенчмарки (Kyle Grablander, 2025, 193 GB, NVMe→NVMe, 10GbE):**
- rsync: 10:34
- rclone: 5:43 (**2.3×**)
- rsyncd (rsync daemon без SSH): 4:01 (**2.6×**)
- fdt: 2:33 (**4.1×**)

**Everpure Data:** rclone (16 потоков) **2.3× быстрее** rsync на том же workload.

**Когда выигрывает rclone:**
- Первая копия (дельта не нужна)
- Много мелких файлов (bounded parallelism)
- Облачные хранилища (S3, B2, Google Drive) — родная поддержка
- Широкие каналы (10GbE+)

**Когда НЕ выигрывает:**
- Инкрементальная синхронизация с редкими изменениями в больших файлах (нет дельты — весь файл заново)
- SSH-only окружения (rclone требует настройку)
- Очень маленькие дельты (rsync быстрее посчитает разницу)

### 2.2 tar+ssh — «олдскульный» стрим

**Идея:** `tar cf - src | ssh host 'tar xf -'` — стрим без checksum'инга, файлы целиком.

**Бенчмарки (Brambley):**
- scp: базовая линия
- tar+ssh: до **8× быстрее scp** на мелких файлах
- rsync проигрывает tar+ssh на гигабитном LAN: ~102 MB/s vs ~113 MB/s

**CSC рекомендация:** tar+ssh для тысяч мелких файлов (docs.csc.fi/data-moving/tar_ssh).

**Когда выигрывает:**
- Первая копия маленьких файлов
- Простота (нет 100+ опций)
- Сжатие `zstd -1 -T0` в трубе — многопоточно

**Когда нет:**
- Инкрементальные обновления
- Прерванная передача (всё заново)
- Огромные файлы (нет прогресса)

### 2.3 ZFS send/receive — «бесконечный масштаб»

**Идея:** блочная репликация на уровне файловой системы. Не сканирует файлы — передаёт изменённые блоки между снапшотами.

**Бенчмарки (Ars Technica, rsync.net):**
- 1 ГБ файл: rsync 26 с CPU vs ZFS send < 3 с
- 40 GiB образ ВМ: ZFS send **289× быстрее** rsync (161× против rsync --inplace)
- Lustre OST: полная копия ZFS 34 мин vs rsync 92 мин
- Инкремент 150k файлов по 8 байт: ZFS 2 мин vs rsync 101 мин

**Преимущества:**
- `-c` (сжатые блоки как есть) — «both sides do less work»
- `-w` raw (шифротекст, без де/ре-шифрования)
- bookmarks вместо хранения снапшотов
- pipe через mbuffer (ssh — частый bottleneck)

**Когда выигрывает:**
- Большие образы ВМ, базы данных
- Постоянная репликация с частыми снапшотами
- Масштаб: объём CPU и данных ∝ дельте, а не полному размеру

**Когда нет:**
- Нет ZFS (btrfs send — слабее)
- Разные ФС на источнике и получателе
- Произвольная синхронизация (нужен снапшот)

### 2.4 DRBD — real-time блочная репликация

**Идея:** блочное зеркало в ядре (Linux). Реплика пишется в момент записи — сканирования нет вообще.

**Протоколы:** A (async), B (semisync), C (sync — самый частый).
**Топология:** до 32 нод.

**Когда выигрывает:** HA-кластеры, real-time replication, БД.
**Когда нет:** не файловая синхронизация, нужен DRBD на обеих сторонах.

### 2.5 Globus — WAN-петабайты

**Идея:** managed file transfer для научных датасетов. N параллельных TCP-потоков, ретраи, чексуммы на стороне сервера.

**Рекомендация ESnet:** стандартный инструмент для передачи больших научных данных.

**Когда выигрывает:**
- WAN с высокой задержкой
- Петабайтные датасеты
- Требуется managed мониторинг

**Когда нет:** обычный админ (нужен Globus subscription/endpoint).

### 2.6 bbcp / FDT — «линейная скорость» WAN

**bbcp (SLAC):** несколько TCP-потоков, «approaching line speeds in the WAN». **НЕ развивается** — MPCDF рекомендует Globus.

**FDT (Fast Data Transfer):** аналог, лучше на миллионах файлов. MPCDF рекомендует Globus.

**Когда выигрывает:** чистый WAN throughput, однонаправленная передача.
**Когда нет:** нужна синхронизация, дельта, безопасность; не развиваются.

### 2.7 Aspera (FASP) — коммерческий UDP

**Идея:** UDP-based транспорт, обгоняет TCP window на высоких RTT. Проприетарный (IBM).

**Когда выигрывает:** очень высокие RTT (трансконтинентальные линки).
**Когда нет:** открытый софт; лицензионные отчисления.

### 2.8 openrsync (OpenBSD) — безопасный форк

**Идея:** re-implementation rsync protocol с современными практиками безопасности. Sandboxing через `pledge()` + `unveil()`. Даже при наличии бага атакующий не может открыть файлы вне unveiled path.

**macOS:** Apple поставляет openrsync начиная с macOS 15 (Sequoia) как `/usr/bin/rsync`.

**Когда выигрывает:** среда с высокими требованиями к безопасности (OpenBSD, macOS).
**Когда нет:** те же фундаментальные ограничения (однопоточность, stat-оверхед). Дельта всё ещё однопоточна.

### 2.9 BorgBackup — дедуплицирующий backup

**Идея:** deduplication + compression + encryption. Append-only репозиторий.

**Особенность:** хеши считаются один раз и переиспользуются — в отличие от rsync, который вычисляет rolling-checksum + strong hash при каждой синхронизации.

**Связанный баг rsync (borg issue #4879):** append-only Borg repo прекрасно уходит обычным rsync, но это означает, что Borg уже посчитал хеши, а rsync всё равно пересчитывает свои.

### 2.10 GNU parallel rsync / fpsync / msrsync — костыли для rsync

**Идея:** N параллельных процессов rsync по шардам дерева.

**Команда:** `find . -type f | parallel -j10 -X rsync -HavR {} host:dst/`

**Когда выигрывает:** дельта-синхронизация с параллелизмом.
**Когда нет:** сложность, возможны конфликты (пересечение шардов), нет единого прогресса.

---

## 3. Сценарии миграции (когда какую альтернативу выбрать)

### Сценарий A: «Просто быстрее на широком канале»
- 10GbE+ линк, много файлов, первая копия
- **Выбор:** rclone --multi-thread-streams=N
- **Ускорение:** 2–4×
- **Цена:** нет дельты при инкременте

### Сценарий B: «Миллионы мелких файлов»
- stat-оверхед > transfer time
- **Выбор 1:** tar+ssh бандлами (проще, быстрее на первой копии)
- **Выбор 2:** rclone с bounded parallelism
- **Выбор 3:** ZFS send (если ФС позволяет)
- **Rsync здесь не оптимизировать** — меняй инструмент.

### Сценарий C: «Постоянная репликация больших данных»
- Образы ВМ, базы, терабайты
- **Выбор:** ZFS send -i (161–289× быстрее rsync)
- **Для real-time:** DRBD

### Сценарий D: «Безопасность превыше всего»
- OpenBSD / macOS
- **Выбор:** openrsync (in-base)
- **Дополнительно:** rsync через SSH, не daemon

### Сценарий E: «Облачные хранилища»
- S3, B2, Backblaze, Google Drive
- **Выбор:** rclone (native cloud API)
- **Rsync:** не поддерживает облачные протоколы

### Сценарий F: «WAN-петабайты»
- Globus (managed), Aspera (UDP, коммерческий), bbcp/FDT (linear TCP)
- **Rsync:** не подходит

### Сценарий G: «Оставить rsync — но ускорить»
- **Рецепт:** `rsync -aH --checksum-choice=xxh128 --compress-choice=zstd --compress-threads=8`
- **--whole-file (-W)** когда канал быстрее дисков
- **Крупный --block-size** уменьшает число хеш-операций
- **--inplace** экономит temp (НО: 161× против 289× у zfs на --inplace)
- **Ускорение:** до 5× (3.1.2 zlib vs 3.2.3 xxh128+lz4: 28.9→153 MB/s)
- **Потолок:** ~350 MB/s на 10GbE (однопоточный лимит)

---

## 4. Резюме: почему люди мигрируют

| Причина | % упоминаний | Основная альтернатива |
|---------|-------------|----------------------|
| Однопоточность / медленно на 10GbE+ | 60% | rclone, parallel rsync |
| AI-контроверза / потеря доверия | 40% | openrsync (macOS), rclone |
| Миллионы мелких файлов | 35% | tar, rclone, ZFS send |
| OOM / высокое потребление памяти | 25% | zfs send, rclone |
| CVE / безопасность | 25% | openrsync, SSH-only |
| WAN производительность | 20% | Globus, bbcp, Aspera |
| GPLv3 | 15% | openrsync, rclone (MIT) |
| Облако | 15% | rclone |
| Сложность CLI | 10% | rclone (чище), tar |

---

## 5. Источники

- https://www.jeffgeerling.com/blog/2025/4x-faster-network-file-sync-rclone-vs-rsync/ — rclone 3.7× faster
- https://kylegrablander.com/2025/05/28/faster-than-rsync/ — rsync vs rclone vs rsyncd vs fdt
- https://blog.everpuredata.com/purely-educational/rclone-vs-rsync/ — rclone vs rsync, 2.3× faster
- https://arstechnica.com/information-technology/2015/03/a-pair-of-40gb-drives-and-zfs-send-receive-vs-rsync/ — ZFS send 289× faster
- https://openzfs.github.io/openzfs-docs/Basic%20Concepts/Operations/Send%20and%20Receive.html
- https://docs.csc.fi/data-moving/tar_ssh/ — tar+ssh рекомендация CSC
- https://fasterdata.es.net/data-transfer-tools/ — ESnet инструменты
- https://slac.stanford.edu/pubs/slactns/tn06/slac-tn-21-001.pdf — SLAC paper on parallel rsync
- https://www.resilio.com/blog/parallel-rsync-methods-and-alternatives — обзор параллельных методов
- https://github.com/oferchen/oc-rsync — Rust reimplementation (no parallelism)
- KB research/rsync-alternatives (doc/research/kb-rsync-*.md) — полные данные
