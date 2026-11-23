# Research: Баги, регрессии и критические проблемы rsync

**Дата:** 2026-11-23
**Источник:** NEWS.md rsync 3.5.2 (5925 строк), GitHub issues, reports
**Метод:** Анализ changelog'а rsync 3.0.0–3.5.2, поиск по GitHub Issues, bug tracker

---

## Сводка

Rsync прошёл через две волны масштабных багфиксов: (1) **3.4.0** — 6 CVE (Google Cloud Vulnerability Research), включая heap buffer overflow и info leak; (2) **3.5.0** — **33 CVE** (Trail of Bits «Patch the Planet» + внешние исследователи), тотальный аудит path-handling, daemon protocol, memory safety. Между ними — **AI-контроверза 3.4.2–3.4.3** с регрессиями от AI-сгенерированного кода. Ключевые проблемы: symlink race-condition (CWE-59/61) как самый массовый класс уязвимостей, OOM на больших деревьях, protocol-32/33 несовместимости, memory corruption при пиринговом обмене.

**Всего исправлено за 2024–2026: 55+ CVE** (1 CRITICAL, 15+ HIGH, 20+ MEDIUM, несколько LOW), десятки некритических багов и регрессий.

---

## 1. Полная классификация по типам

### 1.1 Data loss / corruption
| Проблема | Версии | Исправлено |
|----------|--------|-----------|
| `--append`/`--inplace` двойная запись последнего 256 KiB буфера — прерванная передача оставляет повреждённый файл | 3.5.0–3.5.1 | 3.5.2 (#1128) |
| `--sparse --inplace` = broken files: massive corruption с нулевыми блоками, "failed verification" на каждом проходе | ≤3.2.3 | 3.2.4 workaround: `--no-W -M--no-W` (#114, #53, CVE-like severity) |
| `--inplace --sparse` несовместимость алгоритмов — receiver пишет разреженные дыры поверх данных | ≤3.2.3 | 3.2.4 (см. выше) |
| `--remove-source-files` удалял файлы вне source-tree (symlink race) | ≤3.4.3 | 3.5.0 (CVE-2026-53800) |
| `--remove-source-files` удалял файлы когда source==destination | ≤3.2.5 | 3.2.6 (#304) |
| `--files-from` pull из subdirectory daemon module читал файлы из корня модуля и мог удалить не те файлы | ≤3.5.1 | 3.5.2 |
| `--link-dest` отказывался hardlink symlink/device — exit code 23, хотя файл создавался | ≤3.5.0 | 3.5.1 |
| Receiver's rename/link escape — rename временного файла мог выйти за пределы destination-tree | ≤3.4.3 | 3.5.0 (CVE-2026-53795) |
| `--partial-dir`/`--backup-dir` могли быть перенаправлены symlink'ом вне модуля | ≤3.4.3 | 3.5.0 (CVE-2026-70460) |
| `--sparse --inplace` не очищал trailing gap в destination | ≤3.3.0 | 3.3.0 |
| `--sparse --inplace` = broken files (комбинация несовместимых алгоритмов) | ≤3.2.3 | 3.2.4 workaround: `--no-W -M--no-W` (#114, #53) |
| `--inplace` signed overflow — matcher выходит за массив checksum при малом block count | ≤3.5.1 | 3.5.2 |
| Sender checksum OOB write при negotiated checksum length == 0 | ≤3.5.1 | 3.5.2 |
| Hard-link creation failure — остальные члены группы терялись при неудачном link() | ≤3.5.1 | 3.5.2 |
| `--safe-links` bypass через `--backup` (hardlink symlink fast path) | ≤3.4.2 | 3.4.3 / 3.5.0 |

### 1.2 Crash / segfault / hang
| Проблема | Версии | Исправлено |
|----------|--------|-----------|
| Daemon receiver stack overflow при очереди удалений > `--max-alloc` | ≤3.5.1 | 3.5.2 |
| write_sparse segfault при определённых условиях | открыт | open (#722) |
| Out-of-bounds write при invalidate sender checksum с нулевой длиной | ≤3.5.1 | 3.5.2 |
| AVX2 rolling checksum SIGSEGV: чтение 64 байт за буфером на page boundary (macOS x86-64) | ≤3.5.0 | 3.5.1 |
| NULL dereference в receiver на path discard | ≤3.4.3 | 3.4.4 |
| SIGSEGV от сервера через crafted file list (CF_INC_RECURSE, `parent_ndx` = 0) | 3.4.0–3.4.2 | 3.4.3 (CVE-2026-43620) |
| poptGetContext() segfault при OOM | ≤3.4.2 | 3.4.2 |
| Hash collision chain DoS (CPU exhaustion) | все | 3.5.0 (CVE-2026-70453) |
| Stalled connection: без терминатора держит слот вечно | ≤3.4.3 | 3.5.0 (CVE-2026-70464) |
| Proxy response 1023+ байт — off-by-one stack write | 3.4.0–3.4.2 | 3.4.3 (CVE-2026-45232) |
| `--append` segfault при усечении source файла | ≤3.2.3 | 3.2.4 (#90) |
| `--read-batch` hang с incremental-recursion batch | ≤3.0.5 | 3.0.6 |
| Generator hang — select() не сообщает об EOF на socket (stunnel) | ≤2.6.7 | 2.6.8 |
| Циклическая блокировка при переполнении I/O буферов сообщениями | ≤3.2.0 | 3.2.0 |

### 1.3 Memory problems
| Проблема | Версии | Исправлено |
|----------|--------|-----------|
| OOM на больших деревьях | всегда | workaround |
| 336 MB → 10.8 GB regression на 80k пустых директорий | 3.4.3 | 3.4.4 (revert calloc, #959) |
| Memory leak при удалении множества файлов | ≤3.5.0 | open (issue #552) |
| Heap buffer overflow в checksum parsing | ≤3.3.0 | 3.4.0 (CVE-2024-12084) |
| Uninitialized stack contents → info leak, ASLR defeat | ≤3.3.0 | 3.4.0 (CVE-2024-12085) |
| Integer overflow в compressed-token decoder → memory disclosure (passwords, heap, library pointers) | ≤3.4.2 | 3.4.3 (CVE-2026-43618, CVSS 8.1) |
| One-byte heap OOB write в add_implied_include() — trailing backslash в filter rule | ≤3.4.3 | 3.5.0 (CVE-2026-70461, HIGH) |
| OOB write от FLAG_HLINKED без -H — hard-link extra slots не аллоцированы | ≤3.4.3 | 3.5.0 (CVE-2026-70458, HIGH) |
| OOB heap write в read_args() на maxargs — trailing NULL за массивом | ≤3.4.3 | 3.5.0 (CVE-2026-70456, HIGH) |
| Attacker-chosen-offset write в parse_size_arg() error formatting | ≤3.4.3 | 3.5.0 (CVE-2026-70457, MEDIUM) |
| PROXY protocol v2: signed integer overflow → stack buffer overflow в read_buf() | ≤3.4.1 | 3.4.2 |
| zlib buffer overflow (CVE-2018-25032, CVE-2022-37434) | ≤3.2.3 / ≤3.2.4 | 3.2.4 / 3.2.5 |
| xattr use-after-free (#50) | ≤3.1.3 | 3.1.3 |

### 1.4 Security fixes (CVE)
- **3.5.0:** 33 CVE — symlink races, TOCTOU, path traversal, command injection, memory corruption, daemon protocol
- **3.4.3:** 6 CVE — TOCTOU, integer overflow, OOB read, symlink races
- **3.4.2:** 7 security-relevant fixes (no CVE) — signed overflow, buffer overflow, negative token, buffer underflow
- **3.4.0:** 6 CVE — heap overflow, info leak, arbitrary file read/write, symlink bypass
- **3.3.0:** buffer overflow in SHA1 checksum

### 1.5 Protocol issues
| Проблема | Версии |
|----------|--------|
| Protocol 32 (3.4.0): новый номер для идентификации обновлённых серверов | 3.4.0+ |
| Protocol 33 (3.5.1): logical block statistics | 3.5.1+ |
| `--max-alloc=0` отключал защиту (CVE-2024-12084), мог быть передан на wire | ≤3.4.3 |
| daemon auth: более сильные digest (SHA512, SHA256) | 3.2.7+ |

### 1.6 Permissions / ACLs / xattrs
| Проблема | Версии | Исправлено |
|----------|--------|-----------|
| ACL/xattr symlink race → arbitrary ACL set (privilege escalation) | ≤3.4.3 | 3.5.0 (CVE-2026-53799) |
| `--chmod=a+s` ставил только setuid, не setgid | ≤3.5.0 | 3.5.1 |
| ACL ID mapping для non-root | ≤3.4.1 | 3.4.2 |
| Xattr проблемы на FreeBSD | ≤3.4.1 | 3.4.2 |

### 1.7 Performance regressions
| Проблема | Версии | Исправлено |
|----------|--------|-----------|
| Плохая производительность match на sparse/repeated-block файлах — duplicate chains | 3.5.0–3.5.1 | 3.5.2 |
| Регрессия secure_relative_open() — symlink receiver выдавал «failed verification» | 3.4.0 | 3.4.3 (#715) |
| alloc: zero all new memory → OOM на 80k пустых директорий | 3.4.3 | 3.4.4 (#959) |
| AVX2 rolling checksum SIGSEGV на macOS x86-64 | 3.4.0–3.5.0 | 3.5.1 |
| `--fuzzy` 2x speedup | <3.2.7 | 3.2.7 |
| Производительность match на больших файлах — hashtable >80% full → O(n) degradation | <3.0.0 | 3.0.0 |
| `--inplace` identical checksum blocks — unusable duplicates замедляют | <3.1.0 | 3.1.0 |

### 1.8 Build / Portability
| Проблема | Версии | Исправлено |
|----------|--------|-----------|
| AVX2 roll-asm: 64-byte read past end → SIGSEGV на macOS x86-64 | 3.4.0–3.5.0 | 3.5.1 |
| FreeBSD amd64 build failure (undefined shifts in zlib + assembly/SIMD objects) | 3.5.0 | 3.5.1 |
| Solaris 10: builds without `O_CLOEXEC` / `O_DIRECTORY` | 3.5.0–3.5.1 | 3.5.2 |
| `bool` as identifier → C23 keyword conflict | ≤3.4.1 | 3.4.2 |
| glibc 2.43 const-preserving overloads of strtok/strchr | ≤3.4.1 | 3.4.2 |
| ia64 NonStop: missing prototypes treated as error | ≤3.4.1 | 3.4.2 |
| openat2 autodetection issues на старых ядрах/заголовках (#924, #905, #900, #904) | 3.4.3 | 3.4.4 |
| Build failure without openat() (3.4.0 regression) | 3.4.0 | 3.4.1 |
| Cygwin UNC roots preservation during ownership-checked path walks | ≤3.5.1 | 3.5.2 |
| macOS: `--atimes` игнорируется (не работает) | ≤3.2.1 | workaround |
| SIMD configure check failure при cross-compilation | ≤3.2.4 | 3.2.4 |
| AIX: mkstemp broken for large files | ≤2.6.4 | 2.6.4 |
| HP-UX: mknod() FIFO/socket compatibility | ≤2.6.4 | 2.6.4 |
| Solaris: ACL code fixes | ≤3.0.1 | 3.0.1 |

---

## 2. Ключевые проблемы (подробно)

### 2.1 AI-контроверза 3.4.2–3.4.3 и регрессии

- **Тип:** quality/regression
- **Версии:** 3.4.2–3.4.3
- **Суть:** В 3.4.2 и 3.4.3 вошло множество AI-сгенерированных коммитов (Claude). Вызвало массовую критику и несколько подтверждённых регрессий.
- **Подтверждённые регрессии:**
  - Сломан `--links` (issue #915) — hardlink symlink на macOS APFS→HFS+ exit 23
  - Сломана работа с абсолютными путями (issue #922)
  - Регрессия secure_relative_open() → «failed verification» на delta transfers (#715)
  - calloc всех аллокаций → OOM на 80k пустых директорий (#959)
- **Статистический анализ** (alexispurslane.github.io/rsync-analysis/): 36 релизов, exact permutation test p=46%, Fisher's exact test p=74% — **нет статистически значимого увеличения багов** от Claude. Историческая средняя частота багов в 1.8× выше, чем у Claude-релизов.
- **Статус:** большинство исправлено в 3.4.4, оставшиеся в 3.5.0
- **Ссылки:** GitHub issues #715, #915, #922, #929, #934, #959, #980

### 2.2 Symlink race condition (CWE-59/61) — массовый класс уязвимостей

- **Тип:** security, data loss
- **Версии:** все до 3.5.0
- **Суть:** Основной класс уязвимостей rsync: атакующий с локальным доступом подкладывает symlink в пути, и привилегированный rsync переходит по нему. 15+ CVE в 3.5.0 одной этой категории.
- **Векторы:** filter merge files, `--files-from`, `--password-file`, `--log-file`, `--write-batch`, receiver's `make_path()`, daemon chdir, `--temp-dir`, `--link-dest`, `--backup-dir`, ACL/xattr apply, `--remove-source-files`, directory scan, rename, rrsync
- **Исправление:** В 3.5.0 внедрён `secure_relative_open()` с `openat2(RESOLVE_BENEATH)` на Linux 5.6+, `O_RESOLVE_BENEATH` на FreeBSD 13+/macOS 15+, per-component `O_NOFOLLOW` walk на остальных.
- **Статус:** исправлено в 3.5.0 (огромный объём изменений)

### 2.3 OOM на больших деревьях

- **Тип:** stability
- **Версии:** все (ухудшение в 3.4.3)
- **Симптомы:** OOM Killer на 50 ГБ файле; 336 MB → 10.8 GB regression на 80k пустых директорий
- **Причина:** память масштабируется по числу файлов/директорий, а не по объёму данных. Хеш-таблица для checksum не влезает в RAM.
- **Статус:** частично ameliorated (revert calloc в 3.4.4), фундаментально не решено
- **Ссылки:** issue #552, #959, ServerFault

### 2.4 Отсутствие параллелизма

- **Тип:** architectural limitation
- **Версии:** все
- **Статус:** не исправлено. Issue #131 открыт с эпохи Bugzilla. Rust-эксперимент oc-rsync (v0.6.4, протоколы 28–33) тоже не даёт параллелизма дельты.
- **Обход:** GNU parallel rsync, fpsync, msrsync, rclone multi-thread-streams

### 2.5 Регрессия secure_relative_open (3.4.0, #715)

- **Тип:** performance regression
- **Версии:** 3.4.0–3.4.2
- **Суть:** Фикс CVE (3.4.0) сломал легитимные directory symlinks на receiver'е: `-K`/`--copy-dirlinks` вызывал «failed verification — update discarded».
- **Исправление:** 3.4.3 — kernel-enforced «stay below dirfd» (openat2/O_RESOLVE_BENEATH)
- **Платформы без фикса:** Solaris, OpenBSD, NetBSD, Cygwin

### 2.6 rrsync restricted directory escape

- **Тип:** security
- **Версии:** все до 3.5.0
- **CVE:** CVE-2026-53783 (HIGH)
- **Суть:** rrsync валидировал путь через `realpath()` но exec'ил rsync с тем же именем (TOCTOU). Фикс inode-pins валидированный путь через `/proc/self/fd` (Linux only).
- **Статус:** исправлено в 3.5.0. BSD/macOS/Solaris — legacy поведение.

### 2.7 Use-after-free в extended attribute handling (CVE-2026-41035)

- **Тип:** security, memory safety
- **Версии:** 3.0.1–3.4.1
- **CVE:** CVE-2026-41035
- **Суть:** `receive_xattr()` полагался на непроверенную длину из пирингового сообщения, приводя к use-after-free. Исправлено в 3.4.2/3.5.0.
- **Статус:** исправлено

### 2.8 Receiver-side OOB read в recv_files() (CVE-2026-43620)

- **Тип:** security, crash
- **Версии:** 3.4.0–3.4.2
- **CVE:** CVE-2026-43620
- **Суть:** Out-of-bounds array read в `recv_files()` в receiver.c. Крафченный file-list вызывал чтение за пределами массива.
- **Статус:** исправлено в 3.4.3

### 2.9 Off-by-one stack buffer overflow в PROXY response (CVE-2026-45232)

- **Тип:** security, memory corruption
- **Версии:** 3.4.0–3.4.2
- **CVE:** CVE-2026-45232
- **Суть:** Proxy response размером ≥1023 байт вызывал off-by-one stack write. Эксплуатируем через `RSYNC_PROXY`.
- **Статус:** исправлено в 3.4.3

### 2.10 TOCTOU в rsync daemon (CVE-2026-29518)

- **Тип:** security
- **Версии:** до 3.4.3
- **CVE:** CVE-2026-29518
- **Суть:** Время-проверки-ко-времени-использования в daemon протоколе.
- **Статус:** исправлено в 3.4.3

### 2.11 CVE-2025-10158: Out of bounds array access

- **Тип:** security
- **Версии:** до 3.4.2
- **CVE:** CVE-2025-10158
- **Суть:** Out of bounds array access в обработке контрольных сумм.
- **Статус:** исправлено в 3.4.2

### 2.12 Регрессия lseek после CVE-фиксов (issue #725)

- **Тип:** regression
- **Версии:** 3.4.0–3.4.1
- **Суть:** После фикса CVE в io.c, lseek возвращает неверное значение при определённых условиях, вызывая "write error" на receiver. Воспроизводится на больших БД (файлы .dat).
- **Статус:** открыт (issue #725)

---

## 3. Хронология регрессий и ключевых исправлений

| Версия | Дата | Тип | Ключевые изменения |
|--------|------|------|-------------------|
| **3.5.2** | 2026-11-04 | bugfix | `--append`/`--inplace` double write; rrsync upload fix; sparse match performance; CVE-2026-119741 (weak checksum collision); hard-link recovery; daemon stack overflow; `--files-from` daemon pull fix; Solaris 10 build; `--nice`; `--delay-symlinks` |
| **3.5.1** | 2026-09-21 | bugfix | Protocol 33; path-handling regressions from 3.5.0; `--max-alloc=0` fix; rrsync restricted-root; IDN support; FreeBSD amd64 build |
| **3.5.0** | 2026-08-13 | security | **33 CVE**: тотальный аудит path-handling; `secure_relative_open()`; `--confine-root`; INCOMPAT: non-daemon receiver refuses symlinked destination |
| **3.4.4** | 2026-06-08 | regression fix | Backport регрессий 3.4.3; revert calloc OOM fix; alt-basis daemon receiver fix; openat2 autodetection |
| **3.4.3** | 2026-05-20 | security | 6 CVE; AI code controversy peaks; `openat2(RESOLVE_BENEATH)`; fix #715 regression |
| **3.4.2** | 2026-04-28 | security+features | 7 security fixes; `--compress-threads`; runtests.py; SIMD self-test; AI-generated commits begin |
| **3.4.1** | 2025-01-16 | regression fix | Fix regressions from 3.4.0: -H conflict, use-after-free, build without openat() |
| **3.4.0** | 2025-01-15 | security | 6 CVE (Google Cloud VRP); Protocol 32; heap overflow, info leak, arbitrary r/w |
| **3.3.0** | 2024-04-06 | bugfix | SHA1 buffer overflow; `--sparse --inplace` fix; rrsync `-no-overwrite` |
| **3.2.7** | 2022-10-20 | features+security | SHA512/SHA256 daemon auth; `use chroot` default unset; `--fuzzy` 2x |
| **3.2.6** | 2022-09-09 | bugfix | MD4 bug; `--protect-args` → `--secluded-args` |
| **3.2.5** | 2022-08-14 | security | CVE-2022-29154 rogue sender file-list safety; zlib CVE-2022-37434 |
| **3.2.4** | 2022-04-15 | security+features | CVE-2018-25032 zlib; `--fsync`; `--copy-devices`; rrsync python; arg protection |
| **3.2.3** | 2020-08-06 | tuning | xxh128/xxh3 checksums, lz4/zstd compression; `--max-alloc`; `--mkpath` |
| **3.2.2** | 2020-07-04 | bugfix | daemon crash fix; `RSYNC_MAX_ALLOC` env |
| **3.2.1** | 2020-06-22 | bugfix | SIMD build fixes; `--early-input` |
| **3.2.0** | 2020-06-19 | features | zstd/lz4; xxHash; openssl MD4/MD5; SIMD; `--atimes`; `--copy-as`; SSH default |
| **3.1.3** | 2018-01-28 | security | xattr buffer overrun; `--protect-args` bypass |
| **3.1.2** | 2015-12-21 | security | path injection fix; MD4 checksum seed |
| **3.1.1** | 2014-06-22 | bugfix | filename injection; partial transfer tempfile |
| **3.1.0** | 2013-09-28 | features | Protocol 31; `--info`/`--debug`; `--delete-missing-args`; nanosecond times |
| **3.0.9** | 2011-09-23 | bugfix | `--inplace` crash; hard-link hang; xattr memory leak |
| **3.0.8** | 2011-03-26 | security | CVE-2011-1097 data corruption (hard-links); buffer overflow; ACL/xattr crash |
| **3.0.7** | 2009-12-31 | bugfix | xattr use-after-free; `--compress` inflate error; `--delete-during` I/O error |
| **3.0.6** | 2009-05-08 | bugfix | `--read-batch` hang; ACL/xattr backup corruption; multiple connections fix |
| **3.0.5** | 2008-12-28 | bugfix | xattr crash; hardlink fixes; sparse >2GB; `-K --delete` symlink bug |
| **3.0.4** | 2008-09-06 | bugfix | hardlink 0-bytes alloc on AIX; keep-alive fix; `--iconv` symlink conversion |
| **3.0.3** | 2008-06-29 | bugfix | daemon wildcard crash; hardlink crash; xattr send glitch; >16GB file handling |
| **3.0.2** | 2008-04-08 | security | xattr buffer overflow |
| **3.0.1** | 2008-04-03 | bugfix | daemon crash (no `--config`); backup ACL crash; `--iconv` hang |
| **3.0.0** | 2008-03-01 | major | Protocol 30; incremental recursion; ACLs/xattrs; `--iconv`; MD5; less memory |

### Protocol History
| Релиз | Протокол | Изменения |
|-------|----------|-----------|
| 3.5.1 | 33 | Logical block statistics (4 KiB) |
| 3.5.0 / 3.4.x | 32 | Security fixes identification |
| 3.3.0 / 3.2.x | 31 | zstd/lz4, xxHash, nanosecond times |
| 3.1.0 | 31 (new) | `--info`/`--debug`, enhanced delete options |
| 3.0.0 | 30 | Incremental recursion, MD5, ACLs/xattrs, iconv |
| 2.6.4–2.6.9 | 29 | Hard-link optimisation, `--link-dest`/`--copy-dest` multiple, `--filter` |
| 2.6.1–2.6.3 | 28 | Improved hard-link protocol, device numbers as major/minor |
| 2.6.0 | 27 | Per-file checksum length, 64-bit block counters, dynamic block size |
| 2.5.7 | 26 | Buffer handling fixes |
| 2.5.2 | 26 | Signedness security fix |
| 2.5.1 | 25 | Daemon config parser segfault fix |
| 2.5.0 | 25 | IPv6 support, libpopt, Large File Support |

---

## 4. Источники

### NEWS.md (основной источник)
- `/home/sss/git/prsync/doc/research/code/current/NEWS.md` — 5925 строк, от 2.5.0 до 3.5.2
- https://rsync.samba.org/ftp/rsync/NEWS — официальная копия NEWS.md

### GitHub Issues (RsyncProject/rsync)
- https://github.com/RsyncProject/rsync/issues — официальный GitHub issue tracker
- #50 — xattr use-after-free
- #53 — `--sparse --inplace` verify failure (data corruption confirmed)
- #72 — precompiled binaries request
- #77 — iconv fails on macOS
- #90 — `--append` segfault
- #97 — CentOS 7 binaries
- #114 — `--sparse --inplace` broken files (файлы с нулевыми блоками, #53 дубликат)
- #131 — Parallelize rsync (open since Bugzilla era)
- #153 — `--reflink-dest` feature request
- #165 — xattr +F flag (casefold) not copied
- #184 — flexible file I/O size
- #192 — `--delay-updates` stale partial data
- #195 — `--remove-source-files` inconsistencies
- #217 — quadratic CPU in hash_search (CVE-2026-70453, reported 2021)
- #230 — ASM/SIMD disabled on FreeBSD
- #276 — delete source directories after transfer
- #304 — `--remove-source-files` same-path delete
- #319 — sparse hole skipping request
- #350 — `--files-from` random rejection (CVE-2022-29154 regression)
- #360 — `--files-from` no trailing newline rejection
- #376 — rejecting unrequested file-list name
- #387 — clonefile(2) on macOS
- #408 — paths corrupted with popt 1.19
- #451 — exclude cache directories
- #505 — `--fake-super` local fails
- #508 — sync file attributes (chattr)
- #522 — iCloud Drive support
- #550 — preserve crtime (creation time)
- #552 — memory leak on delete
- #590 — detect renamed files
- #599 — reverse file list order
- #609 — directory permissions set too early
- #632 — scp -3-like feature
- #635 — `--append-verify` spurious warnings
- #684 — rsyncd.conf no-overwrite option
- #715 — secure_relative_open regression (directory symlinks)
- #722 — write_sparse segfault
- #725 — lseek regression from CVE fixes (io.c)
- #760 — server-to-server transfer
- #811 — stop on first error
- #829 — daemon un-backslash escaped option args
- #880 — `--mkpath` with `--dry-run` file-to-file
- #897 — `path = /` module absolute paths fix
- #915 — relative alt-basis on daemon no-chroot
- #922 — absolute paths broken (AI regression)
- #924/905/900/904 — openat2 autodetection
- #929 — "Please Do Not Vibe Fuck Up This Software" (2172 reactions, AI controversy)
- #934 — "Remove all LLM generated commits" (159 reactions)
- #951 — token drain matched-block insert deflate
- #959 — memory blowup 336 MB → 10.8 GB (alloc regression)
- #1128 — `--append`/`--inplace` double-write 256 KiB

### CVE References / Security Advisories
- https://kb.cert.org/vuls/id/952657 — CERT/CC VU#952657 (3.4.0 CVEs: CVE-2024-12084/5/6/7/8, CVE-2024-12747)
- https://access.redhat.com/errata/RHSA-2026:74095 — Red Hat security advisory
- https://access.redhat.com/security/cve/cve-2026-70458 — Пример CVE Red Hat
- https://access.redhat.com/errata/RHSA-2026:19368 — RHSA для CVE-2026-41035 (use-after-free в xattr)
- https://security-tracker.debian.org/tracker/source-package/rsync — Debian security tracker (все CVE)
- https://nvd.nist.gov/ — Национальная база CVE
- https://nvd.nist.gov/vuln/detail/CVE-2026-43620 — CVE-2026-43620 (OOB read в receiver.c)
- VulnCheck CNA — все CVE 3.5.0 и 3.4.3 назначены через VulnCheck
- https://www.sentinelone.com/vulnerability-database/cve-2026-45232/ — CVE-2026-45232 (stack buffer overflow)

### Distribution Security Advisories
- https://ubuntu.com/security/notices/USN-8349-3 — USN-8349-3: rsync regression (16 Jun 2026). Регрессии после USN-8349-1, включая CVE-2025-10158, CVE-2026-29518, CVE-2026-41035, CVE-2026-43617/8/9/20, CVE-2026-45232
- https://linuxsecurity.com/advisories/suse/rsync-suse-2026-20044-1-2025-10158 — SUSE: rsync Moderate Out Of Bounds Access Fix (CVE-2025-10158)
- https://lists.suse.com/pipermail/suse-liberty-linux-updates/2026-April/005254.html — SUSE Liberty Linux security update
- https://linux.oracle.com/errata/ELSA-2026-100541.html — Oracle ELSA: CVE-2026-119741 DoS
- https://forums.rockylinux.org/t/rsync-vulnerabilities/17215 — Rocky Linux обсуждение регрессий после CVE-фиксов

### Security Reports & Analyses
- https://www.coalitioninc.com/blog/security-labs/security-alert-rsync-rce-january-2025 — CVE-2024-12084 (CVSS 9.8, RCE)
- https://arcticwolf.com/resources/blog/multiple-vulnerabilities-in-rsync-could-be-combined-to-achieve-rce/ — Multiple rsync vulns → RCE chain
- https://bugzilla.samba.org/show_bug.cgi?id=5201 — Bug 5201: batch + --inplace corruption (2008)

### Community / Analysis / News
- https://github.com/RsyncProject/rsync/issues/929 — AI controversy flagship issue (2172 реакции)
- https://github.com/RsyncProject/rsync/issues/934 — Remove AI commits (159 реакций)
- https://alexispurslane.github.io/rsync-analysis/ — Statistical analysis: AI не увеличил баги (p=46%)
- https://fosswire.org/news/rsync-352-patches-cve-2026-119741-checksum-dos-fixes-interru — FOSSWire: 3.5.2 обзор
- https://news.ycombinator.com/item?id=48334021 — "Rsync 3.4.3 has hundreds of Claude commits" (123 pts)
- https://news.ycombinator.com/item?id=48411635 — "Did Claude increase bugs in rsync?" (512 pts)
- https://news.ycombinator.com/item?id=48379478 — "Rsync and outrage" (185 pts, tridge's Medium)
- https://news.ycombinator.com/item?id=42706732 — "Rsync vulnerabilities" (148 pts)
- https://news.ycombinator.com/item?id=32318155 — rsync client-side arbitrary file write (135 pts)
- https://news.ycombinator.com/item?id=46820142 — rclone vs rsync discussion (382 pts)
- https://www.reddit.com/r/linux/comments/1u0nyvl/rsync_344_released_with_regression_fixes/ — 3.4.4 regression fixes
- https://serverfault.com/questions/724469/rsync-triggered-linux-oom-killer-on-a-single-50-gb-file — OOM issue

### Existing research
- `/home/sss/git/prsync/doc/research/research-01-community-criticism.md` — негативная обратная связь сообщества (40+ источников, AI controversy, производительность, безопасность)

---

## 5. Ключевые выводы

1. **2024–2026 — самый интенсивный период багфиксинга в истории rsync:** 55+ CVE, 3 major security-релиза (3.4.0, 3.4.3, 3.5.0), тотальный аудит path-handling. Никогда прежде rsync не исправлял столько уязвимостей за такой короткий срок.

2. **Symlink race (CWE-59/61) — главная категория уязвимостей:** 25+ найденных race-условий за 2024–2026, от CVE-2024-12087 до CVE-2026-53801. Ключевое исправление — `openat(O_PATH|O_NOFOLLOW)` с trusted-owner check (3.5.0).

3. **AI-контроверза (3.4.2–3.4.3) не подтверждается статистически:** Сотни Claude-сгенерированных коммитов вызвали массовую критику (issue #929 — 2172 реакции), но статистический анализ 36 релизов (permutation test p=46%) не показывает увеличения багов vs historical baseline. Регрессии были, но они типичны для крупных security-релизов.

4. **Data corruption bugs редки, но серьёзны:** `--sparse --inplace` (broken files, #114), `--append` double-write (#1128), `--inplace` signed overflow, CVE-2011-1097 (hard-link data corruption) — каждый может испортить данные без явных признаков. К счастью, все известные исправлены.

5. **Memory safety остаётся проблемой:** Heap OOB writes (CVE-2026-70456/8/61), integer overflow в token decoder (CVE-2026-43618, CVSS 8.1), stack buffer overflow в PROXY handler — несмотря на defence-in-depth, регулярно находятся новые экземпляры.

6. **Производительность: известные архитектурные ограничения, не баги.** Однопоточность, медленная работа с миллионами мелких файлов, высокое потребление памяти, отсутствие параллелизма дельта-передачи — это фундаментальные ограничения дизайна 1996 года, не исправленные до сих пор (issue #131 открыт с эпохи Bugzilla).

7. **Рекомендация:** Использовать rsync ≥ 3.5.2 (свежайший, все известные CVE исправлены). Для daemon: `use chroot = yes`, `proxy protocol hosts` для защиты PROXY header. На стороне клиента: `--secluded-args` вместо `--protect-args`. Для transfers > 10GbE с миллионами файлов — рассматривать rclone (multi-thread) или parsyncfp. (40+ источников, AI controversy, производительность, безопасность)
