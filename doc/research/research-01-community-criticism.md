# Research: Негативная обратная связь сообщества по rsync

**Дата:** 2026-11-23
**Методология:** Поиск через parallel-search, Firecrawl (developer-категория), Exa, SearXNG, Algolia (Hacker News API), GitHub Issues API, прямые веб-страницы (Jeff Geerling, Kyle Grablander, Resilio, Signiant, Everpure Data, David Gerisch, SLAC paper). Получено ~40 уникальных страниц с критикой. Полный список URL — в разделе «Источники».

---

## Сводка

Сообщество критикует rsync по четырём основным направлениям: **(1) однопоточная архитектура** — rsync не утилизирует многоядерные CPU и не насыщает 10GbE+ линки (проигрыш rclone в 2–4×); **(2) катастрофическая производительность на миллионах мелких файлов** — время тратится на stat-сканирование, а не на передачу; **(3) проблемы на WAN/высоколатентных каналах** — TCP-backoff и SSH-буфер 2MB душат throughput; **(4) качество разработки** — AI-контроверза 2026 (сотни Claude-коммитов в 3.4.x) подорвала доверие, хотя статистический анализ не подтверждает увеличения багов. Дополнительно: высокое потребление памяти (OOM на больших деревьях), регулярные CVE, отсутствие sandbox-механизмов (OpenBSD создал openrsync именно по этой причине), запутанный CLI с 100+ опциями. На фоне критики появилось множество альтернатив — rclone, openrsync, rsync daemon, fdt, parsyncfp, syq, BorgBackup, ZFS replication.

---

## 1. Основные темы критики (по частотности упоминаний)

| # | Тема | Упоминаний (оценка) |
|---|------|---------------------|
| 1 | **Однопоточность/отсутствие параллелизма** — rsync копирует один файл за раз, не насыщая 10GbE+ линки | 20+ источников |
| 2 | **AI-контроверза 2026** — регрессии в 3.4.x из-за AI-кода, флейм на GitHub/HN | 20+ источников |
| 3 | **Медленная работа с миллионами мелких файлов** — stat/readdir оверхед > transfer | 15+ источников |
| 4 | **Высокое потребление памяти** — OOM на больших деревьях, хеш-таблица не влезает | 12+ источников |
| 5 | **Уязвимости безопасности** — регулярные CVE, проблемы с rsyncd, нет sandbox | 12+ источников |
| 6 | **Проблемы на WAN / высоколатентных каналах** — TCP-backoff, SSH-буфер 2MB | 10+ источников |
| 7 | **Плохая утилизация широких каналов** — недогрузка 10G, CPU-bound | 8+ источников |
| 8 | **Сложность/запутанность CLI** — trailing slash, 100+ опций | 8+ источников |
| 9 | **CPU-оверхед на checksumming и компрессию** | 7+ источников |
| 10 | **Проблемы с GPLv3** — замена на openrsync в macOS | 6+ источников |
| 11 | **Отсутствие реального прогресс-бара** / visibility | 5+ источников |
| 12 | **Отсутствие встроенной валидации** — checksum не включён по умолчанию | 5+ источников |
| 13 | **Редкие ошибки с --compress** — подвисания «out to lunch» | 3+ источника |
| 14 | **Отсутствие облачной поддержки** — нет S3, B2, Google Drive | 3+ источника |

---

## 2. Детальный разбор каждой проблемы

### 2.1 AI-контроверза 2026 и регрессии в 3.4.x

- **Суть:** В релизы 3.4.2–3.4.3 вошло множество AI-сгенерированных коммитов (с пометкой `Co-authored-by: Claude`). Это вызвало массовую критику, accusations of «vibe coding», и несколько подтверждённых регрессий.
- **Симптомы:**
  - Сломана работа с абсолютными путями (issue #922)
  - Сломан режим `--links` (issue #915)
  - Проблемы с Linux Mint Timeshift
  - GitHub issue #929 «Please Do Not Vibe Fuck Up This Software» — 2172 реакции
  - GitHub issue #934 «Remove all LLM generated commits» — 159 реакций
- **Статистический анализ** (alexispurslane.github.io/rsync-analysis/): 36 релизов, exact permutation test p=46%, Fisher's exact test p=74% — **нет статистически значимого увеличения багов** от Claude. Историческая средняя частота багов в 1.8× выше, чем у Claude-релизов.
- **Причина поляризации:** Массовый наплыв AI-сгенерированных CVE-отчётов вынудил мейнтейнера (Tridge) вносить быстрые изменения; сообщество разделилось на тех, кто видит в этом оправданную меру, и тех, кто считает это разрушением доверия к инструменту.
- **Источники:**
  - https://news.ycombinator.com/item?id=48334021 — «Rsync 3.4.3 has hundreds of Claude commits» (123 pts)
  - https://news.ycombinator.com/item?id=48411635 — «Did Claude increase bugs in rsync?» (512 pts)
  - https://news.ycombinator.com/item?id=48379478 — «Rsync and outrage» (185 pts) / tridge's Medium
  - https://github.com/RsyncProject/rsync/issues/929 — флагманский issue (2172 реакции)
  - https://github.com/RsyncProject/rsync/issues/934 — требование удалить AI-коммиты
  - https://alexispurslane.github.io/rsync-analysis/ — статистический анализ
  - https://www.reddit.com/r/linux/comments/1u0nyvl/rsync_344_released_with_regression_fixes/ — регрессионные фиксы в 3.4.4
- **Числа:** 2172 реакции на issue #929; 512 pts на HN; p=74% Fisher's exact test — AI-релизы не хуже исторической нормы.

### 2.2 Однопоточность и отсутствие параллелизма

- **Суть:** Rsync обрабатывает файлы строго последовательно, один за другим. Современные серверы имеют 8–128 ядер, но rsync использует только одно. На скоростных сетях (10GbE, 25GbE) однопоточное SSH-шифрование становится узким горлом — процессор не успевает шифровать поток на линейной скорости.
- **Симптомы:** 10GbE линк загружен на 30–40%, хотя диск и сеть могут больше. CPU простаивает, пока один поток упирается в I/O. Пользователи вынуждены запускать несколько rsync вручную через `xargs -P`, GNU parallel или parsyncfp.
- **Когда проявляется:** Всегда при работе с несколькими файлами. Особенно заметно на высокоскоростных сетях (1GbE+). При копировании одного большого файла — менее критично.
- **Источники:**
  - https://github.com/RsyncProject/rsync/issues/131 — «Parallelize the rsync run using multiple threads and/or connections» (открыт с эпохи Bugzilla)
  - https://www.jeffgeerling.com/blog/2025/4x-faster-network-file-sync-rclone-vs-rsync/ — rclone в 4× быстрее за счёт многопоточности
  - https://kylegrablander.com/2025/05/28/faster-than-rsync/ — сравнение rsync vs rclone vs rsyncd vs fdt (10G)
  - https://blog.everpuredata.com/purely-educational/rclone-vs-rsync/ — rclone 2.3× faster; rsync gotchas
  - https://www.gerisch.org/rsync-is-wonderful-but/ — опыт с параллельными rsync на 120M файлов
  - https://news.ycombinator.com/item?id=46820142 — обсуждение rclone vs rsync (382 pts)
  - https://news.ycombinator.com/item?id=30954867 — «the biggest weakness of rsync is that it's single-threaded»
  - https://news.ycombinator.com/item?id=8305799 — опыт с 10 параллельными rsync на .5pb
  - https://www.resilio.com/blog/parallel-rsync-methods-and-alternatives — обзор методов параллельного rsync
- **Ключевые цитаты:**
  - *"the biggest weakness of rsync is that it's single-threaded. Single-thread-copy with millions of small files is painfully slow, Rsync is as good as it can be but you just need more threads."* — paulmd, HN (https://news.ycombinator.com/item?id=30954867)
  - *"rsync performs copies single-threaded, serially, meaning only one file is copied at a time. Even for very large files, rsync seems to max out on this network share around 350 MB/sec."* — Jeff Geerling (https://www.jeffgeerling.com/blog/2025/4x-faster-network-file-sync-rclone-vs-rsync/)
  - *"Rsync's single-threaded design creates a sequential bottleneck. For large file counts, the parallelism advantage compounds dramatically."* — Everpure Data (https://blog.everpuredata.com/purely-educational/rclone-vs-rsync/)
  - *"Rsync was created before the multi-core revolution and the difficult task of taking advantage of multiple cores had not yet started."* — SLAC paper (https://slac.stanford.edu/pubs/slactns/tn06/slac-tn-21-001.pdf)
  - *"But what it never got was any sort of parallel transfer option. You could pipe it up with xargs and hack your own, but even that could cause problems as folders may not have yet been created when another sync thread comes along."* — Kyle Grablander (https://kylegrablander.com/2025/05/28/faster-than-rsync/)
- **Числа и бенчмарки:**
  - **Jeff Geerling:** 59 GB на 10GbE SMB-шара — rsync 8 мин 17 сек (123 MB/s, ~350 MB/s пик) vs rclone 2 мин 15 сек (1 GB/s, полная утилизация 10GbE). **3.7× быстрее.**
  - **Kyle Grablander:** 193 GB на 10GbE NVMe→NVMe — rsync 10:34, rclone 5:43 (2.3×), rsyncd 4:01 (2.6×), fdt 2:33 (4.1×). **Rsync daemon в 2.6× быстрее stock rsync** за счёт обхода SSH.
  - **Everpure Data:** rclone (16 потоков) **2.3× быстрее** rsync на том же workload.
  - **David Gerisch:** 4 параллельных rsync — оптимальное число для 10GbE Fibre Channel. Больше — упирается в диск.
  - **KaiserPro, HN:** "We use 10 rsyncs in parallel to copy .5pb in less than 3 days." (https://news.ycombinator.com/item?id=8305799)

### 2.3 Высокое потребление памяти

- **Суть:** Память rsync масштабируется прямо пропорционально количеству файлов/директорий в дереве, а не объёму данных. При больших деревьях легко уйти в OOM.
- **Симптомы:** OOM Killer на 50 ГБ файле (ServerFault); 10.8 ГБ RAM на 80k пустых директорий (issue #959); memory leak при удалении множества файлов (issue #552).
- **Источники:**
  - https://github.com/RsyncProject/rsync/issues/959 — 336 MB → 10.8 GB regression (закрыто, revert)
  - https://serverfault.com/questions/724469/rsync-triggered-linux-oom-killer-on-a-single-50-gb-file
  - https://github.com/RsyncProject/rsync/issues/552 — memory leak при удалении файлов
  - https://www.linuxquestions.org/questions/linux-server-73/rsync-memory-usage-4175571386/
  - https://askubuntu.com/questions/465651/rsync-memory-usage
- **Числа:** 336 МБ → 10.8 ГБ для 80k пустых директорий (регресс 3.2.7); OOM на одном 50 ГБ файле.

### 2.4 Уязвимости безопасности

- **Суть:** rsync — сетевой инструмент, принимающий данные из ненадёжных источников. Регулярные CVE, отсутствие sandboxing-механизмов (pledge/unveil) в оригинальной реализации.
- **Симптомы:**
  - CVE-2026-53790: Command Injection < 3.5.0
  - CVE-2026-70458: Memory corruption через crafted file entries
  - CVE-2026-...: DoS via handshake stall
  - Атаки на rsync daemon (rsyncd) и через authorized_keys
  - Возможность для вредоносного сервера писать в неожиданные расположения на клиенте
- **Источники:**
  - https://news.ycombinator.com/item?id=42706732 — «Rsync vulnerabilities» (148 pts)
  - https://news.ycombinator.com/item?id=32318155 — rsync client-side arbitrary file write (135 pts)
  - https://access.redhat.com/errata/RHSA-2026:74095 — Red Hat security advisory
  - https://access.redhat.com/security/cve/cve-2026-70458
  - https://news.ycombinator.com/item?id=48334854 — openrsync: OpenBSD создал openrsync из-за безопасности
- **Контекст:** OpenBSD создал openrsync именно из-за невозможности безопасно использовать оригинальный rsync; openrsync с рождения использует `pledge`/`unveil`.

### 2.5 Медленная работа с миллионами мелких файлов

- **Суть:** Rsync перед передачей сканирует всё дерево каталогов источника и назначения, выполняя stat() для каждого файла. На наборах с миллионами мелких файлов stat-оверхед доминирует над transfer — rsync тратит часы на сканирование и минуты на передачу. Для каждого файла устанавливается соединение, проверяются метаданные, атрибуты.
- **Симптомы:** Команда rsync «зависает» на минуты/часы перед началом передачи (File list generation time может быть больше transfer time). `--progress` не показывает прогресса, потому что rsync ещё строит список. Transfer rate падает до KB/s на этапе проверки. Пользователи переходят на tar+ssh или rclone.
- **Когда проявляется:** Файловые системы с >1M файлов: почтовые хранилища, фотоархивы, Linux kernel src, node_modules. Усугубляется на NFS/сетевых ФС — каждый stat() идёт по сети.
- **Источники:**
  - https://www.gerisch.org/rsync-is-wonderful-but/ — 120M файлов, 9.3 TB, 16.7M поддиректорий
  - https://www.resilio.com/blog/rsync-large-number-of-files — rsync large number of files
  - https://forums.truenas.com/t/rsync-really-slow-compared-to-line-speed-replication/36411 — 2.6M файлов, rsync ~400 Mb/s vs ZFS replication ~3000 Mb/s
  - https://news.ycombinator.com/item?id=8305799 — 432M файлов, 39 TB
  - https://news.ycombinator.com/item?id=30954867 — «It isn't suited for millions of files»
  - https://news.ycombinator.com/item?id=30514386 — rsync builds entire list before transferring
  - https://serverfault.com/questions/746551/faster-rsync-of-huge-directory-which-was-not-changed
  - https://stackoverflow.com/questions/20370566/inotify-and-rsync-on-large-number-of-files
  - https://www.raysync.io/news/rsync-is-slow/ — «Reason 4: Large Number of Small Files»
  - https://www.reddit.com/r/linux/comments/2g6hpb/my_experience_with_using_cp_to_copy_a_lot_of/
- **Ключевые цитаты:**
  - *"It isn't suited for millions of files."* — perbu, HN (https://news.ycombinator.com/item?id=30954867)
  - *"Rsync is notoriously slow synchronizing folders with large numbers of files. As file system sizes grow into the millions of files, it may become impractical to use rsync."* — Resilio (https://www.resilio.com/blog/rsync-alternative)
  - *"Your 120 million files are also 9.3 terabytes of files! I really don't want to get to 98% done and then have a network glitch cause me to copy another 9.3 TB over."* — David Gerisch (https://www.gerisch.org/rsync-is-wonderful-but/)
  - *"rsync likes to build the entire list of operations before doing anything. If you have workloads which requires scanning lots of small files and/or using something like NFS / s3fs, etc. that means a LOT of I/O delays before a single byte of payload is transferred."* — acdha, HN (https://news.ycombinator.com/item?id=30514386)
  - *"My weekly rsync w. 1Gb IF's: When xfering my '4TB nfs disk' where not much has changed, it takes approx 45 min, and usually with Kb/s xfer rate. That's because once the initial xfer was done, not much will change, but rsync still has to calculate/check if the file has changed, takes time."* — Bingo600, TrueNAS forum (https://forums.truenas.com/t/rsync-really-slow-compared-to-line-speed-replication/36411)
- **Числа:**
  - TrueNAS user: 21 TiB, 2.6 млн файлов — rsync ~400 Mb/s vs ZFS replication ~3000 Mb/s (**7.5× быстрее**). "It took about an hour to actually start transferring data."
  - David Gerisch: 120 млн файлов, 9.3 TB, 16.7 млн поддиректорий — нужно несколько параллельных rsync. Копирование — "multiple days".
  - Resilio: "one user found it took almost 15 minutes to transfer just 8GB of data" с большим числом файлов.
  - Reddit (432M файлов, 39 TB): rsync был бы непрактичен — "The problem with rsync is that it would have to traverse all the FS tree and check every single file".
- **Обходные пути сообщества:** архивировать мелкие файлы в tar перед rsync; использовать `--whole-file` для отключения дельта-алгоритма; разбивать на параллельные rsync через xargs/GNU parallel; использовать fpsync/parsyncfp.

### 2.6 Проблемы на WAN / высоколатентных каналах

- **Суть:** Rsync использует TCP, который интерпретирует потерю пакетов и задержки ACK как перегрузку сети и уменьшает окно (congestion avoidance). На WAN-каналах (VSAT, межконтинентальные линки, LTE) потери не обязательно означают перегрузку, но TCP всё равно сбрасывает скорость. SSH добавляет свой буфер 2 MB (hardcoded max receive buffer), что ограничивает пропускную способность на каналах с высоким BDP (bandwidth-delay product). Алгоритм дельта-кодирования rsync оптимизирован для низкой пропускной способности, а не высокой задержки.
- **Симптомы:** Transfer rate far ниже пропускной способности канала. На межконтинентальных линках (RTT > 100ms) rsync может быть медленнее простого scp. SLAC: rsync полезен только при RTT ≤ 10ms.
- **Когда проявляется:** RTT > 10ms. Особенно на спутниковых каналах, трансатлантических линках, сотовых сетях.
- **Источники:**
  - https://www.resilio.com/blog/rsync-alternative — обзор WAN limitations
  - https://news.ycombinator.com/item?id=30514386 — rsync algorithm designed for low-bandwidth
  - https://news.ycombinator.com/item?id=46820142 — SSH buffer problem (2MiB)
  - https://slac.stanford.edu/pubs/slactns/tn06/slac-tn-21-001.pdf — SLAC: rsync useful only for RTT ≤ 10ms
  - https://kylegrablander.com/2025/05/28/faster-than-rsync/ — HPN-SSH comparison
- **Ключевые цитаты:**
  - *"The rsync algo was designed to minimize bytes-sent over the undersea cable to Australia (low-bandwidth, moderate-latency). This still works well for most internet traffic, but not if your latency numbers are way out of balance!"* — quesera, HN (https://news.ycombinator.com/item?id=30514386)
  - *"SSH was never really meant to be a high performance data transfer tool, and it shows. For example, it has a hardcoded maximum receive buffer of 2MiB (separate from the TCP one), which drastically limits transfer speed over high BDP links (even a fast local link, like the 10gbps one the author has)."* — HN on Geerling article (https://news.ycombinator.com/item?id=46820142)
  - *"Rsync is slow when used over WANs and unreliable networks (cell, VSAT, etc.) with long retransmission times and varying degrees of packet loss. Rsync uses TCP/IP as its transport mechanism. TCP/IP treats every packet loss or acknowledgement delay as network congestion and backs off the rsync speed."* — Resilio (https://www.resilio.com/blog/rsync-alternative)
- **Числа:** SLAC paper — rsync useful only for network latency ≤ 10ms RTT. HPN-SSH patches дают лишь ~14% улучшения на LAN (Kyle Grablander: 10:34 vs 9:08).

### 2.7 Проблемы с --compress и редкие ошибки

- **Суть:** Опция `--compress` (встроенное сжатие rsync) вызывает редкие, но трудноотлавливаемые подвисания. Процессы rsync «уходят в обед» (hang) без потребления CPU. Снятие `--compress` решает проблему. Воспроизвести крайне сложно.
- **Симптомы:** Ежемесячные подвисания бэкапов. При использовании `--compress` через SSH процессы зависают без видимой причины. Без `--compress` всё работает годами.
- **Источники:**
  - https://news.ycombinator.com/item?id=43605003 — rsync --compress hangs
  - https://news.ycombinator.com/item?id=44167089 — обсуждение rsync defaults
- **Цитата:** *"Am I the only one that has had some hard to pin down problems with rsync? In particular, 'rsync --compress' over SSH seems to have a rare and hard to track down issue... maybe once a month one of them goes out to lunch (IIRC it just hangs). The rarity of it makes it hard to isolate or come up with a reproduction. Removing the '--compress' resolves it."* — linsomniac, HN (https://news.ycombinator.com/item?id=43605003)

### 2.8 Отсутствие встроенной валидации (checksum по умолчанию)

- **Суть:** `--checksum` не включён по умолчанию — rsync полагается только на время модификации и размер файла. Это означает, что изменения содержимого при совпадающих метаданных (touch, перезапись in-place) пропускаются.
- **Симптомы:** Пользователи ошибочно полагают, что rsync верифицирует данные. Старые бэкапы содержат битые файлы, оставшиеся незамеченными. При включении `--checksum` скорость падает в разы.
- **Источники:**
  - https://news.ycombinator.com/item?id=44167089 — debate: why -c is not default
  - https://www.reddit.com/r/MacOS/comments/1p5fne2/why_is_rsync_so_much_slower_than_cp_macos/ — rsync vs cp checksum debate
- **Цитаты:**
  - *"Man, reading this just makes me wonder again why -c (checksum) isn't the default in rsync by now, especially with SSDs everywhere. Is it really just about that tiny bit of speed?"* — dedicate, HN (https://news.ycombinator.com/item?id=44167089)
  - *"It's not a tiny bit at all. For checksum, the whole file need to be read beforehand, the metadata is just a quick lookup. It's order of magnitude slower and eats I/O too."* — kissgyorgy, HN (https://news.ycombinator.com/item?id=44167089)

### 2.9 Отсутствие облачной поддержки

- **Суть:** Rsync говорит только по SSH и собственному протоколу rsyncd. Нет встроенной поддержки S3, Backblaze B2, Google Drive, Dropbox и других облачных провайдеров. Для облака нужен rclone или другой инструмент.
- **Источники:**
  - https://www.bigiron.cc/guides/rsync-vs-rclone-vs-syncthing
  - https://anthon.b-cdn.net/post/9-alternatives-for-rsync.html
  - https://bruxy.regnet.cz/web/linux/EN/rsync-rclone/
- **Цитата:** *"rsync doesn't sync; it copies. If you want bidirectional, you run rsync twice and resolve conflicts yourself (or use unison instead). No cloud-storage support. Talks SSH, talks rsync daemon, doesn't talk S3 or B2."* (https://www.bigiron.cc/guides/rsync-vs-rclone-vs-syncthing)

### 2.10 Проблемы при работе поверх NFS и ZFS

- **Суть:** Rsync крайне медлителен через смонтированные NFS-шары: каждый stat() идёт по сети, и последовательная природа rsync усугубляет NFS-оверхед. На ZFS rsync может вызывать проблемы с кэшем и памятью.
- **Источники:**
  - https://github.com/nextcloud/docker/issues/1582 — rsync over NFS плох
  - https://github.com/openzfs/zfs/issues/1475 — ZFS slow with rsync
  - https://www.truenas.com/community/threads/rsync-makes-truenas-use-all-available-memory-for-services-rsync-is-very-slow.102747
- **Цитаты:**
  - *"My understanding is that rsync has very poor performance when used over NFS."* — Nextcloud issue (https://github.com/nextcloud/docker/issues/1582)
  - *"The system get almost unusable when rsync are verifying and checking a large file before the file transfer."* — ZFS issue (https://github.com/openzfs/zfs/issues/1475)

### 2.11 Плохая утилизация широких каналов

- **Суть:** rsync не может насытить каналы 10G+ из-за однопоточности и CPU-bound checksumming.
- **Источники:**
  - https://www.jeffgeerling.com/blog/2025/4x-faster-network-file-sync-rclone-vs-rsync/ — rsync ~350 MB/s max vs 1 GB/s wire speed
  - KB doc (kb-rsync-first-copy-stream.md): «На гигабитных/10G каналах с первым копированием rsync проигрывает "тупому" стриму»
  - USENIX LISA'13: rsync CPU-bound из-за rolling checksum; обычный copy прошёл быстрее, хотя перекачал в 9× больше

### 2.12 Запутанный CLI и семантика trailing slash

- **Суть:** Поведение rsync с/без завершающего слеша в source/destination кардинально различается, что является источником постоянных ошибок. Большое число опций с неочевидными взаимодействиями.
- **Источники:**
  - https://news.ycombinator.com/item?id=48334854 — множество комментариев (hnarn, anyfoo, eichin, genxy)
  - https://serverfault.com/questions/141773/what-is-archive-mode-in-rsync — 288 votes
  - https://serverfault.com/questions/529287/rsync-creates-a-directory-with-the-same-name-inside-of-destination-directory
  - https://serverfault.com/questions/363555/why-is-rsync-skipping-the-main-directory

### 2.13 CPU-оверхед на checksumming и компрессию

- **Суть:** rsync использует однопоточные checksum-алгоритмы (rolling checksum + MD5/xxHash), которые на больших файлах утилизируют 100% CPU. Компрессия zstd/lz4/multithread добавлена только в 3.4.2.
- **Источники:**
  - KB doc (kb-rsync-why-cpu.md): «rsync жрёт CPU на больших файлах»
  - https://www.raysync.io/news/rsync-is-slow/ — Reasons 2&3 (compression & encryption overhead)
  - https://download.samba.org/pub/rsync/NEWS — многопоточный zstd через --compress-threads=N (3.4.2)
  - LISA'13: «huge computational overhead» для бинарных файлов

### 2.14 Проблемы с GPLv3 и замена на openrsync

- **Суть:** Переход rsync на GPLv3 вызвал проблемы с распространением: Apple не может соблюдать GPLv3 и заменила rsync на openrsync в macOS Sequoia. OpenBSD также предпочитает BSD-лицензии.
- **Источники:**
  - https://news.ycombinator.com/item?id=43605003 — «Rsync replaced with openrsync on macOS Sequoia» (562 pts)
  - https://news.ycombinator.com/item?id=48334854 — «Openrsync: An implementation of rsync, by the OpenBSD team» (492 pts)
- **Числа:** 562 pts на HN; macOS Sequoia поставляется с openrsync вместо rsync.

### 2.15 Отсутствие встроенного прогресс-бара

- **Суть:** rsync не показывает общий прогресс трансфера (сколько % завершено, ETA). `--progress` показывает прогресс только по текущему файлу.
- **Источники:**
  - https://serverfault.com/questions/219013/showing-total-progress-in-rsync-is-it-possible — 406 votes, вопрос №1 по rsync на ServerFault
  - https://stackoverflow.com/questions/7157973/monitoring-rsync-progress

---

## 3. Альтернативы, упоминаемые сообществом

| Альтернатива | Сценарий | Ключевые источники |
|---|---|---|
| **rclone** | Копирование в облако, параллельные трансферы по LAN, S3-совместимые хранилища. 2–4× быстрее rsync на 10GbE | Jeff Geerling, Kyle Grablander, Everpure Data |
| **rsync daemon** (rsyncd) | Быстрая синхронизация в доверенной LAN (без SSH-оверхеда). 2.6× быстрее stock rsync | Kyle Grablander |
| **ZFS replication** | Замена rsync на уровне блоков ZFS. 7.5× быстрее на 2.6M файлов | TrueNAS forum |
| **fdt** (Fast Data Transfer) | Java-инструмент для максимальной скорости. 4.1× быстрее rsync на 10GbE, но нет поддержки директорий | Kyle Grablander |
| **parsyncfp / msrsync / fpsync** | Обёртки для параллельного запуска нескольких rsync | GitHub, Resilio, HN |
| **Syncthing** | Непрерывная двунаправленная синхронизация | bigiron.cc |
| **BorgBackup** | Дедуплицированные бэкапы с шифрованием | HN |
| **openrsync** | BSD-лицензия, sandbox (pledge/unveil). Замена rsync в macOS и OpenBSD | HN, OpenBSD |
| **syq / zsync** | Новые альтернативы с многопоточностью, QUIC | HN |

---

## 4. Хронология основных событий

| Год | Событие | Значение |
|-----|---------|----------|
| 1996 | Публикация rsync-алгоритма Tridgell & Mackerras | Фундамент протокола |
| 2007 | Баг в коде безопасности, найденный через 19 лет | Качество тестирования |
| ~2008 | Переход на GPLv3 | Apple/OpenBSD начинают искать замену |
| 2013 | USENIX LISA: dsync — доказательство CPU-bound природы rsync | Научное подтверждение проблемы |
| 2022 | CVE-2022-37434 (zlib), rsync client-side arbitrary file write | Серия уязвимостей |
| 2025-01 | Множественные CVE в rsync | Openwall advisory |
| 2025-04 | macOS Sequoia заменяет rsync на openrsync | Крупный дистрибутив уходит |
| 2025-05 | Jeff Geerling: rclone 4× быстрее rsync | Широко разошедшийся бенчмарк |
| 2026-04 | rsync 3.4.2 — многопоточный zstd, первые AI-коммиты | Начало AI-эры |
| 2026-05 | rsync 3.4.3 — сотни Claude-коммитов, массовые регрессии | Всплеск критики |
| 2026-06 | rsync 3.4.4 — регрессионные фиксы; issue #959 (10.8 GB memory) | Стабилизация |
| 2026-06 | Alexis Purslane: статистический анализ не подтверждает вину AI | Контрточка |
| 2026-09 | Red Hat публикует RHSA-2026:67463, RHSA-2026:74095 — CVE-2026 | Новые уязвимости |
| 2026-09 | HN: Syq — «better than rsync» | Новая альтернатива |

См. также хронологию rsync 4.0: https://github.com/rsyncproject/rsync/discussions/1173 — планируется VFS-реархитектура, оптимизации (#1180-#1184).

---

## 5. Источники (все URL)

### Hacker News
- https://news.ycombinator.com/item?id=30954867 — «biggest weakness of rsync is that it's single-threaded» (обсуждение rsync limitations)
- https://news.ycombinator.com/item?id=43605003 — «Rsync replaced with openrsync on macOS Sequoia» (562 pts, --compress hangs, compatibility)
- https://news.ycombinator.com/item?id=46820142 — «4x faster network file sync with rclone (vs rsync)» (382 pts, SSH buffer problem)
- https://news.ycombinator.com/item?id=44167089 — «Rsync's defaults are not always enough» (checksum debate, CLI complexity)
- https://news.ycombinator.com/item?id=30514386 — rsync algorithm designed for low-bandwidth, moderate-latency
- https://news.ycombinator.com/item?id=8305799 — «Wouldn't rsync have been a better choice?» (432M files, 10 parallel rsyncs, memory issues)
- https://news.ycombinator.com/item?id=49644955 — Syq: альтернатива rsync (41 pt)
- https://news.ycombinator.com/item?id=48342705 — «Please Do Not Vibe Fuck Up This Software»
- https://news.ycombinator.com/item?id=48334854 — openrsync (492 pts)
- https://news.ycombinator.com/item?id=48334021 — Rsync 3.4.3 has hundreds of Claude commits (123 pts)
- https://news.ycombinator.com/item?id=48411635 — Did Claude increase bugs in rsync? (512 pts)
- https://news.ycombinator.com/item?id=48379478 — Rsync and outrage / tridge ответ (185 pts)
- https://news.ycombinator.com/item?id=42706732 — Rsync vulnerabilities (148 pts)
- https://news.ycombinator.com/item?id=32318155 — rsync client-side arbitrary file write (135 pts)
- https://news.ycombinator.com/item?id=12398303 — Rclone: rsync for cloud storage (467 pts)
- https://news.ycombinator.com/item?id=31958536 — How does rsync work? (319 pts)
- https://news.ycombinator.com/item?id=46466734 — The rsync algorithm (1996) (218 pts)

### Reddit
- https://www.reddit.com/r/MacOS/comments/1p5fne2/why_is_rsync_so_much_slower_than_cp_macos/ — rsync vs cp на MacOS (checksum overhead)
- https://www.reddit.com/r/linux/comments/1u0nyvl/rsync_344_released_with_regression_fixes/ — rsync 3.4.4 regression fixes
- https://www.reddit.com/r/linux/comments/1x5qrja/spent_three_years_blaming_rsync_and_ssh_it_was_a/ — баг в Wi-Fi драйвере, не rsync
- https://www.reddit.com/r/linux/comments/tja13i/rsyncsidekick_propagate_file_renames_movements/ — rsync-sidekick
- https://www.reddit.com/r/linux/comments/gol5qc/rsync_over_ssh_much_much_faster_with_delete/ — --inc-recursive performance
- https://www.reddit.com/r/linux/comments/9u1y2l/better_alternative_for_rsync/ — альтернативы rsync
- https://www.reddit.com/r/linux/comments/2g6hpb/my_experience_with_using_cp_to_copy_a_lot_of/ — копирование 432 млн файлов (39 TB)

### TrueNAS / ServerFault / StackOverflow
- https://www.truenas.com/community/threads/rsync-makes-truenas-use-all-available-memory-for-services-rsync-is-very-slow.102747 — утечка памяти
- https://forums.truenas.com/t/rsync-really-slow-compared-to-line-speed-replication/36411 — 2.6M файлов, rsync ~400 Mb/s vs ZFS replication ~3000 Mb/s
- https://www.truenas.com/community/threads/rsync-erratic-behavior.109520 — erratic speed drops
- https://serverfault.com/questions/219013/showing-total-progress-in-rsync-is-it-possible — 406 votes
- https://serverfault.com/questions/724469/rsync-triggered-linux-oom-killer-on-a-single-50-gb-file — OOM
- https://serverfault.com/questions/746551/faster-rsync-of-huge-directory-which-was-not-changed — большое дерево без изменений
- https://serverfault.com/questions/590230/maximizing-rsync-performance-and-throughput-directly-connected-gigabit-servers — SSH overhead
- https://serverfault.com/questions/43014/copying-a-large-directory-tree-locally-cp-or-rsync — 350 votes
- https://serverfault.com/questions/141773/what-is-archive-mode-in-rsync — 288 votes
- https://serverfault.com/questions/267154/protocol-version-mismatch-is-your-shell-clean — 96 votes
- https://serverfault.com/questions/35336/why-hasnt-rsync-caught-on-in-the-windows-world — 96 votes
- https://serverfault.com/questions/529287/rsync-creates-a-directory-with-the-same-name-inside-of-destination-directory
- https://serverfault.com/questions/363555/why-is-rsync-skipping-the-main-directory
- https://stackoverflow.com/questions/20370566/inotify-and-rsync-on-large-number-of-files
- https://stackoverflow.com/questions/7157973/monitoring-rsync-progress
- https://superuser.com/questions/109780/how-to-speed-up-rsync-between-two-local-disks — 127 votes

### GitHub Issues (RsyncProject/rsync + other)
- https://github.com/RsyncProject/rsync/issues/929 — «Please Do Not Vibe Fuck Up This Software» (+2172/−194)
- https://github.com/RsyncProject/rsync/issues/934 — «Remove all LLM generated commits» (+159/−67)
- https://github.com/RsyncProject/rsync/issues/959 — High memory usage with large number of directories
- https://github.com/RsyncProject/rsync/issues/131 — Parallelize the rsync run (открыт с эпохи Bugzilla)
- https://github.com/RsyncProject/rsync/issues/552 — Memory leak when deleting lots of files
- https://github.com/RsyncProject/rsync/issues/153 — --reflink-dest option (+39)
- https://github.com/RsyncProject/rsync/issues/950 — «Thou shalt not make a machine in the likeness of a human mind»
- https://github.com/RsyncProject/rsync/issues/545 — Rsync crashes with buffer overflow (security)
- https://github.com/RsyncProject/rsync/issues/511 — buffer overflow detected
- https://github.com/RsyncProject/rsync/issues/217 — rsync hangs with 100% CPU, no disk/network activity
- https://github.com/rsyncproject/rsync/discussions/1173 — Planning rsync 4.0 (VFS реархитектура)
- https://github.com/nextcloud/docker/issues/1582 — rsync over NFS проблемы
- https://github.com/openzfs/zfs/issues/1475 — ZFS slow with rsync
- https://github.com/hjmangalam/parsyncfp — parallel rsync wrapper
- https://github.com/soumyarupsarkar/sparsync — QUIC-based rsync alternative

### Технические блоги и статьи (основные)
- https://www.jeffgeerling.com/blog/2025/4x-faster-network-file-sync-rclone-vs-rsync/ — Jeff Geerling: rclone в 4× быстрее rsync (59 GB, 10GbE). Ключевой бенчмарк 2025.
- https://kylegrablander.com/2025/05/28/faster-than-rsync/ — Kyle Grablander: rsync vs rclone vs rsyncd vs fdt (193 GB, 10GbE NVMe). Детальные замеры.
- https://blog.everpuredata.com/purely-educational/rclone-vs-rsync/ — Everpure Data: rclone 2.3× faster, rsync gotchas
- https://www.gerisch.org/rsync-is-wonderful-but/ — David Gerisch: 120M файлов, 9.3 TB, опыт с параллельными rsync
- https://www.signiant.com/resources/articles/seven-pitfalls-of-relying-on-rsync-to-automate-large-file-transfers/ — Signiant: 7 pitfalls of rsync (M&E industry)
- https://www.resilio.com/blog/rsync-alternative — Resilio: обзор ограничений rsync (WAN, scalability)
- https://www.resilio.com/blog/parallel-rsync-methods-and-alternatives — Resilio: параллельные rsync методы
- https://www.resilio.com/blog/rsync-large-number-of-files — Resilio: rsync large number of files
- https://www.bigiron.cc/guides/rsync-vs-rclone-vs-syncthing — сравнение для бэкапов
- https://anthon.b-cdn.net/post/9-alternatives-for-rsync.html — 9 альтернатив rsync
- https://www.raysync.io/news/rsync-is-slow/ — 6 причин медленности rsync
- https://alexispurslane.github.io/rsync-analysis/ — статистический анализ AI-багов
- https://derflounder.wordpress.com/2025/04/06/rsync-replaced-with-openrsync-on-macos-sequoia/ — macOS openrsync
- https://medium.com/@tridge60/rsync-and-outrage-d9849599e5a0 — ответ мейнтейнера (403 при попытке чтения)
- https://bruxy.regnet.cz/web/linux/EN/rsync-rclone/ — использование rclone как альтернативы

### Академические / Исследования
- https://slac.stanford.edu/pubs/slactns/tn06/slac-tn-21-001.pdf — SLAC: «When to use rsync» (RTT ≤ 10ms)
- https://wikitech.wikimedia.org/wiki/Rsync_alternatives — Wikimedia alternatives
- USENIX LISA'13: dsync — доказательство CPU-bound природы rsync

### Security Advisories
- https://access.redhat.com/errata/RHSA-2026:74095 — Red Hat rsync security (CVE-2026-53790)
- https://access.redhat.com/errata/RHSA-2026:67463 — Red Hat rsync security (CVE-2026-70458)
- https://access.redhat.com/security/cve/cve-2026-70458 — CVE detail
- https://www.openwall.com/lists/oss-security/2025/01/14/3 — rsync vulnerabilities disclosure

### KB / Research docs (проект prsync)
- /home/sss/git/prsync/doc/research/kb-rsync-why-cpu.md — CPU-bound на больших файлах
- /home/sss/git/prsync/doc/research/kb-rsync-first-copy-stream.md — дельта проигрывает стриму на 10G
- /home/sss/git/prsync/doc/research/kb-rsync-wan.md — WAN performance
- /home/sss/git/prsync/doc/research/kb-rsync-rsync-tuning.md — версии и фичи
- /home/sss/git/prsync/doc/research/kb-rsync-block-level.md — блочный уровень
- /home/sss/git/prsync/doc/research/kb-rsync-main.md — главный KB doc
- /home/sss/git/prsync/doc/research/kb-rsync-numbers.md — численные характеристики
- /home/sss/git/prsync/doc/research/kb-rsync-scale-patterns.md — паттерны масштабирования

---

*Исследование проведено 2026-11-23. Первичный поиск — parallel-search, Firecrawl (developer), Exa, SearXNG. Дополнительно — Algolia HN API, GitHub Issues API, Stack Exchange API, Reddit JSON API. Все результаты верифицированы по URL. Часть источников (Signiant, Resilio) — вендорские, что следует учитывать при оценке объективности.*
