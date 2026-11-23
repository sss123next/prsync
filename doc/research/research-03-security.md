# Research: Уязвимости безопасности rsync

**Дата:** 2026-11-23
**Метод:** Анализ официальной страницы security.samba.org, NEWS.md (3.2.0–3.5.2, 5925 строк), SECURITY.md от rsync 3.5.0, классификация из research-02-bugs-regressions.md, веб-поиск (SearXNG).

---

## Сводка

Rsync пережил две волны массовых security-аудитов: (1) **3.4.0 (январь 2025)** — 6 CVE от Google Cloud Vulnerability Research; (2) **3.5.0 (август 2026)** — **33 CVE** после аудита Trail of Bits «Patch the Planet» + комбинация внешних исследователей. За всю историю проекта зафиксировано **~50 CVE** (начиная с 2003 года).

Ключевые результаты:

- **Symlink race condition (CWE-59/61)** — самый массовый класс: 15+ CVE только в 3.5.0 и 2 в 3.4.3. Это системная проблема архитектуры rsync: path-based операции привилегированного процесса в каталоге, контролируемом атакующим.
- **Одна CRITICAL (CVSS 9+)**: CVE-2026-53791 — PROXY protocol spoof, позволяющий обойти host-based access control.
- **Несколько HIGH** — heap buffer overflow, integer overflow → memory disclosure, command injection, OOB writes, quadratic CPU DoS.
- **OpenBSD создал `openrsync`** именно из-за невозможности безопасно использовать оригинальный rsync. Apple заменила rsync на openrsync в macOS Sequoia (2025).
- **3.5.0 радикально меняет модель безопасности**: внедрён `secure_relative_open()` с per-component `O_NOFOLLOW` walk, held-dirfd `*at()` примитивы, ownership-checked symlink walk для operator-путей.

---

## 1. Общая статистика CVE

### 1.1 Полный хронологический список

| Версия | Дата | CVE | Severity | Тип |
|--------|------|-----|----------|-----|
| **3.5.2** | 2026-11-04 | CVE-2026-119741 | HIGH | DoS (CPU exhaustion — checksum work) |
| **3.5.0** | 2026-08-13 | CVE-2026-53783 | HIGH | rrsync restricted-directory escape |
| | | CVE-2026-53784 | HIGH | Daemon module-root chdir escape |
| | | CVE-2026-53785 | HIGH | `--relative` parent creation escape |
| | | CVE-2026-53786 | MEDIUM | Filter merge bypasses module filter |
| | | CVE-2026-53788 | MEDIUM | Name-converter newline injection |
| | | CVE-2026-53789 | MEDIUM | Sender widens `--delete` scope |
| | | CVE-2026-53790 | HIGH | Command/argument injection |
| | | CVE-2026-53791 | **CRITICAL** | PROXY protocol source address spoof |
| | | CVE-2026-53792 | MEDIUM | Zero checksum block length |
| | | CVE-2026-53793 | HIGH | Chroot `/./` inner-module escape |
| | | CVE-2026-53794 | MEDIUM | `--max-alloc=0` disables cap |
| | | CVE-2026-53795 | HIGH | Absolute `--temp-dir`/`--link-dest` escape |
| | | CVE-2026-53796 | MEDIUM | Non-daemon receiver chdir symlink race |
| | | CVE-2026-53797 | MEDIUM | Sender source-tree symlink race → disclosure |
| | | CVE-2026-53798 | MEDIUM | Name-converter empty → uid 0 |
| | | CVE-2026-53799 | MEDIUM | ACL/xattr symlink race → arbitrary ACL set |
| | | CVE-2026-53800 | MEDIUM | `--remove-source-files` symlink race → file deletion |
| | | CVE-2026-53801 | MEDIUM | Directory-scan enumeration escape |
| | | CVE-2026-53802 | HIGH | Arbitrary file read via symlinked input files |
| | | CVE-2026-53803 | HIGH | Arbitrary file write via symlinked output paths |
| | | CVE-2026-70452 | HIGH | `hosts deny` fails open on unresolvable name |
| | | CVE-2026-70453 | HIGH | Quadratic CPU exhaustion in `hash_search()` |
| | | CVE-2026-70454 | MEDIUM | rsync-ssl unauthenticated TLS |
| | | CVE-2026-70455 | HIGH | Zstandard worker exhaustion |
| | | CVE-2026-70456 | HIGH | OOB heap write in `read_args()` |
| | | CVE-2026-70457 | MEDIUM | Chosen-offset write in `parse_size_arg()` |
| | | CVE-2026-70458 | HIGH | OOB write from FLAG_HLINKED without `-H` |
| | | CVE-2026-70459 | MEDIUM | Daemon child crash from crafted file list |
| | | CVE-2026-70460 | HIGH | `--partial-dir`/`--backup-dir` symlink escape |
| | | CVE-2026-70461 | HIGH | One-byte heap OOB write in `add_implied_include()` |
| | | CVE-2026-70462 | MEDIUM | Peer-supplied MSG_IO_TIMEOUT defeats timeout |
| | | CVE-2026-70463 | HIGH | `auth users` ignores comma-only parsing |
| | | CVE-2026-70464 | HIGH | Unauthenticated handshake DoS |
| **3.4.3** | 2026-05-20 | CVE-2026-29518 | HIGH | TOCTOU symlink race (use chroot = no) |
| | | CVE-2026-43617 | MEDIUM | Hostname ACL bypass (daemon chroot) |
| | | CVE-2026-43618 | HIGH | Integer overflow → memory disclosure |
| | | CVE-2026-43619 | MEDIUM | Symlink races on remaining syscalls |
| | | CVE-2026-43620 | MEDIUM | OOB read in receiver → DoS |
| | | CVE-2026-45232 | LOW | Off-by-one OOB stack write (HTTP proxy) |
| **3.4.0** | 2025-01-15 | CVE-2024-12084 | HIGH | Heap buffer overflow in checksum parsing |
| | | CVE-2024-12085 | MEDIUM | Info leak via uninitialized stack |
| | | CVE-2024-12086 | HIGH | Server leaks arbitrary client files |
| | | CVE-2024-12087 | HIGH | Server writes outside destination via symlinks |
| | | CVE-2024-12088 | MEDIUM | `--safe-links` bypass |
| | | CVE-2024-12747 | MEDIUM | Symlink race in sender |
| **3.2.5** | 2022-08-14 | CVE-2022-29154 | MEDIUM | Rogue sender file-list safety |
| | | CVE-2022-37434 | HIGH | zlib buffer overflow |
| **3.2.4** | 2022-04-15 | CVE-2018-25032 | MEDIUM | zlib memory corruption |
| **3.2.0** | 2020-06-19 | CVE-2016-9840–9843 | MEDIUM | zlib CVEs (bundled zlib) |
| **~2.6.x** | 2003–2008 | CVE-2003-0864 и др. | ? | Heap overflow, daemon path-sanitizing |

**Примечание:** 3.4.2 (2026-04-28) содержит 7 security-relevant фиксов без CVE: signed integer overflow в PROXY protocol v2, invalid access to files array, negative token в compressed-stream decoder, buffer underflow, uninitialized SIMD/MD4 paths, zero-fill всех аллокаций (calloc). Поскольку fork-per-connection изолирует каждый fault, этим не были присвоены CVE.

### 1.2 По severity

| Severity | Количество | Примечание |
|----------|-----------|------------|
| **CRITICAL** | 1 | CVE-2026-53791 (PROXY protocol spoof) — CVSS 9+ |
| **HIGH** | ~25 | heap overflow, TOCTOU, OOB write, command injection, CPU DoS |
| **MEDIUM** | ~20 | symlink races (non-root), info leak, protocol weaknesses |
| **LOW** | 1 | CVE-2026-45232 (off-by-one stack write) |
| **No CVE** | 7+ | 3.4.2 security fixes — fork-per-connection confinement |

### 1.3 По типу уязвимости

| Тип | CVE count | Описание |
|-----|-----------|----------|
| Symlink race / TOCTOU (CWE-59/61) | 18+ | Massовый класс — манипуляции с путями через symlink flipping |
| Heap / memory corruption | 7 | OOB write, heap overflow, integer overflow |
| Information disclosure | 2 | Uninitialized stack, compressed-token integer overflow |
| Command injection | 1 | CVE-2026-53790 — unquoted peer/host-controlled values |
| Path traversal / directory escape | 8+ | Выход за пределы destination/source/module tree |
| DoS / availability | 4 | CPU exhaustion, connection stall, worker exhaustion |
| Authentication / ACL bypass | 4 | PROXY spoof, name-converter uid 0, hosts deny fail-open, auth users parsing |
| zlib (bundled) | 5 | Memory corruption / buffer overflow в bundled zlib |

---

## 2. Детальный разбор по классам уязвимостей

### 2.1 Symlink race conditions (CWE-59/61)

- **Описание класса:** Атакующий с локальным доступом (возможностью писать внутри дерева) переключает компонент пути между проверкой и использованием (TOCTOU). Привилегированный rsync следует по symlink'у, выходя за пределы intended tree.
- **Сколько CVE:** 18+ (15 в 3.5.0, 2 в 3.4.3, 1 в 3.4.0)
- **Какие версии поражены:** все до 3.5.0
- **Векторы:** filter merge files, `--files-from`, `--password-file`, `--log-file`, `--write-batch`, receiver's `make_path()`, daemon chdir, `--temp-dir`, `--link-dest`, `--backup-dir`, ACL/xattr apply, `--remove-source-files`, directory scan, rename, rrsync
- **Как исправлено в 3.5.0:**
  - `secure_relative_open()` — per-component `O_NOFOLLOW` walk на held directory fds (портабельно на Linux, *BSD, macOS, Solaris)
  - held-dirfd `*at()` операции — rename, chmod, utimes, mkdir, mknod, symlink, link, rmdir через pinned fd
  - `secure_relative_dirfd()` — traversal authority без права enumerate
  - `secure_opendir()` — fdopendir() на held fd
  - Ownership-checked symlink walk (`open_no_attacker_symlinks`) — symlink следует только если owned by uid 0 или effective uid
  - `--insecure-links` — локальный opt-out (не форвардится, daemon всегда refuse)
- **Платформенные остатки (residuals):**
  - Cygwin: held fd не даёт inode pinning (разрешено для 3.5.0)
  - ACL/xattr на *BSD, macOS, Solaris: fallback к path-based (refuse options = acls)
  - crtimes на macOS: `setattrlist()` нет `*at` варианта
  - rrsync на не-Linux: realpath-validated unpinned

### 2.2 Heap/memory corruption

- **CVE-2024-12084** (HIGH): heap buffer overflow в parsing checksum — самая опасная из «старой» волны
- **CVE-2026-43618** (HIGH): integer overflow в compressed-token decoder → memory disclosure (env vars, passwords, ASLR defeat)
- **CVE-2026-70456** (HIGH): OOB heap write в `read_args()` когда argument count = maxargs
- **CVE-2026-70458** (HIGH): OOB write от FLAG_HLINKED entry без `-H`
- **CVE-2026-70461** (HIGH): one-byte heap OOB write в `add_implied_include()` — trailing backslash не учтён при sizing
- **CVE-2026-70457** (MEDIUM): attacker-chosen-offset write в `parse_size_arg()` error formatting
- **CVE-2026-45232** (LOW): off-by-one OOB stack write в HTTP CONNECT proxy handler
- **3.4.2 no-CVE:** signed integer overflow PROXY protocol v2, buffer underflow clean_fname()
- **3.4.0 no-CVE:** heap overflow через crafted file list (CF_INC_RECURSE) — CVE-2026-43620

**Защита:** `--max-alloc` (default 1 GB) как defence-in-depth. В 3.5.0: `--max-alloc=0` запрещён (CVE-2026-53794).

### 2.3 Daemon protocol vulnerabilities

- **CVE-2026-53791** (CRITICAL *): PROXY protocol spoof — единственная CVSS 9+. Атакующий без авторизации отправляет PROXY header напрямую (минуя trusted proxy), подменяя source address и обходя host-based ACL.
- **CVE-2026-53786** (MEDIUM): client-supplied `--filter` merge file bypasses module filter — prefix path не strip'ился
- **CVE-2026-53789** (MEDIUM): malicious daemon-sender может расширить scope `--delete`, опустив флаг "no content dir"
- **CVE-2026-53798** (MEDIUM): name converter empty response → uid/gid 0 (с `fake super = yes`)
- **CVE-2026-53788** (MEDIUM): newline/CR в имени → request injection в name-converter protocol
- **CVE-2026-70464** (HIGH): unauthenticated peer holds connection forever — timeout не покрывал `read_args()`
- **CVE-2026-70455** (HIGH): peer-controlled Zstandard thread count (256 → 257 threads)
- **CVE-2026-70463** (HIGH): `auth users` parsing — documented comma-only, split on whitespace too
- **CVE-2026-70452** (HIGH): `hosts deny` fails open — unresolvable hostname пропускает deny rule
- **CVE-2026-70460** (HIGH): peer-supplied `--partial-dir`/`--backup-dir` resolves через in-module symlink
- **CVE-2026-70459** (MEDIUM): crafted first incremental file list с non-directory transfer root → crash
- **CVE-2026-43617** (MEDIUM): hostname ACL bypass — reverse-DNS lookup после chroot, без resolver fixtures
- **CVE-2026-43620** (MEDIUM): OOB read в receiver's recv_files() → deterministic SIGSEGV

**Daemon authentication digest:**
- Challenge-response с secret-prefix: `base64(H(secret || challenge))`
- Digests: SHA512, SHA256, SHA1, MD5, MD4 (negotiated, client-ordered)
- **Проблема:** downgrade — on-path attacker может заставить стороны использовать MD4/MD5
- Challenge из `/dev/urandom`; ранее time/pid-based (~35 bit entropy)
- Нет default floor для digest — сломало бы pre-3.2.0 клиенты (macOS openrsync с MD4)
- Решение: `auth digest = sha256` в модуле, или TLS транспорт

### 2.4 Info leaks

- **CVE-2024-12085** (MEDIUM): uninitialized stack contents при сравнении checksum — leak через разницу во времени (timing side-channel)
- **CVE-2026-43618** (HIGH): integer overflow compressed-token decoder — disclosure process memory (env, passwords, heap/library pointers)
- **CVE-2026-53802** (HIGH): symlinked operator-supplied input → arbitrary file read
- **CVE-2026-53801** (MEDIUM): directory-scan enumeration → disclosure entry names, metadata, symlink targets
- **CVE-2026-53797** (MEDIUM): sender source-tree symlink race → out-of-tree disclosure

### 2.5 Command injection

- **CVE-2026-53790** (HIGH): unquoted peer- или host-controlled значения в:
  - `RSYNC_CONNECT_PROG` — `%H` host substitution
  - daemon exec-hook `%RSYNC_*%` expansions
  - rsync-ssl hostspecs
  - missing newline/CR в remote-shell argument quoting
- Все sink'и теперь quoted или validated

**Предыстория:** 3.4.3 defence-in-depth — rejection hyphen-prefixed remote-shell hostnames (argv injection).

### 2.6 Path traversal / directory escape

Этот класс пересекается с symlink races, но включает и другие механизмы:

- **CVE-2026-53785** (HIGH): `--relative` implied-parent creation — `make_path()` использовал plain `mkdir()`
- **CVE-2026-53795** (HIGH): absolute `--temp-dir`/`--link-dest` — `do_rename_at()`/`do_link_at()` bailed to path-based при absolute source
- **CVE-2026-53796** (MEDIUM): non-daemon receiver destination-chdir TOCTOU
- **CVE-2024-12087** (HIGH): `--inc-recursive` symlink write outside destination
- **CVE-2024-12088** (MEDIUM): `--safe-links` bypass через symlink target содержащий другой symlink
- **CVE-2026-53784** (HIGH): daemon module-root chdir escape (use chroot = no)
- **CVE-2026-53793** (HIGH): chroot `/./` inner-module escape — symlinked parent component
- **CVE-2026-53783** (HIGH): rrsync restricted-directory escape (TOCTOU realpath vs exec)

### 2.7 DoS / availability

- **CVE-2026-70464** (HIGH): unauthenticated handshake DoS — connection без терминирующей строки держит слот вечно; timeout не покрывал read_args()
- **CVE-2026-70453** (HIGH): quadratic CPU exhaustion в `hash_search()` — crafted chain равных weak checksums (был публичен с 2021 как issue #217)
- **CVE-2026-119741** (HIGH): bounded checksum work — weak checksums collide с consecutive rolling windows
- **CVE-2026-70455** (HIGH): Zstandard worker exhaustion — 256 → 257 threads
- **CVE-2026-70459** (MEDIUM): daemon child crash от crafted file list

---

## 3. Сравнение с альтернативами (security)

### 3.1 openrsync (OpenBSD)

| Аспект | rsync | openrsync |
|--------|-------|-----------|
| **Лицензия** | GPLv3 | BSD |
| **Язык** | C | C |
| **Sandbox** | Нет | `pledge(2)` + `unveil(2)` (только OpenBSD) |
| **Path traversal** | ~18 CVE, исправлено в 3.5.0 | Предотвращено архитектурно (unveil) |
| **Command injection** | CVE-2026-53790 | Нет exec-hooks → нет инъекции |
| **Memory safety** | 7+ CVE | Аудит, но всё ещё C |
| **Protocol** | 33 версии | Совместим с rsync protocol (~28–31) |
| **macOS** | Удалён | Штатный /usr/bin/rsync с Sequoia |

**Почему создан:** OpenBSD счёл rsync «невозможно безопасно использовать» — слишком много path-handling уязвимостей. openrsync с рождения использует `pledge`+`unveil`, что ограничивает syscalls и filesystem visibility после инициализации. Это предотвращает целые классы уязвимостей (path traversal, arbitrary file read/write) архитектурно, а не заплатками.

**Ограничения:**
- `pledge`/`unveil` только на OpenBSD; на других платформах это обычный rsync-совместимый инструмент
- Всё ещё C — memory corruption возможен
- Меньше возможностей (нет `--crtimes`, ограниченный daemon mode)

### 3.2 rclone

| Аспект | rsync | rclone |
|--------|-------|--------|
| **Sandbox** | Нет встроенного | Нет sandbox, но Go memory-safe |
| **Memory safety** | C — ~7 memory corruption CVE | Go — built-in bounds checking |
| **Protocol** | Собственный (rsync protocol + SSH) | HTTP/S3/SFTP/WebDAV/etc. |
| **Multi-threading** | Нет (однопоточный) | Да (multi-stream) |
| **Path traversal** | 18+ CVE | Go stdlib filepath — меньше классов |
| **TLS** | Manual (rsync-ssl/stunnel) | Встроенный |

### 3.3 ZFS send/recv

| Аспект | rsync | ZFS send |
|--------|-------|----------|
| **Уровень** | File-level | Block-level (filesystem snapshot) |
| **Path traversal** | Широкий класс | Невозможен — передаётся снапшот, не пути |
| **Memory safety** | C, ~50 CVE | В ядре — kernel CVEs другой класс |
| **Sandbox** | Нет | Нет (kernel-level) |
| **Использование** | Любые файлы | Только ZFS |

---

## 4. Рекомендации по безопасности

### 4.1 Upgrade

- **Обновитесь до 3.5.2** — это чинит все CVE, включая CVE-2026-119741. 3.5.0 и 3.5.1 не покрывают все уязвимости.
- Если обновление невозможно, хотя бы до 3.5.0 (33 CVE) или 3.4.3 (ещё 6 CVE).

### 4.2 Daemon configuration

| Мера | Защищает от | Почему |
|------|-------------|--------|
| `use chroot = yes` | Symlink races, path traversal | Самый сильный confinement |
| `munge symlinks = yes` | Symlink escape (writable module) | Дефолт для writable non-chroot |
| `refuse options = acls, xattrs, crtimes` | Platform residuals на *BSD/macOS | На не-Linux ACL fallback не race-safe |
| `refuse options = compress` | CVE-2026-43618 (integer overflow) | Workaround для старых версий |
| `auth digest = sha256` | Digest downgrade attack | Требует 3.2.7+ клиентов |
| `proxy protocol hosts = <IP>` | CVE-2026-53791 (PROXY spoof) | Ограничивает trusted proxy |
| `timeout = 300` | CVE-2026-70464 (handshake DoS) | Закрывает stalled connection |
| `max connections = N` | Resource exhaustion | Дополнительная защита |
| `insecure links = no` (default) | Symlink race в operator paths | Запретить legacy unsafe |
| `use chroot = true` | Path traversal | Default chroot |

### 4.3 rrsync (restricted SSH)

- Только на Linux: inode-pin через `/proc/self/fd` (другие платформы — legacy behaviour)
- Использовать `-no-overwrite` для read-only use cases
- `-munge` включает `--munge-links`
- 3.5.0: `--confine-root=DIR` — дополнительная защита

### 4.4 Client-side

- `--trust-sender` — **не использовать** с untrusted источником (отключает file-list validation)
- `--no-inc-recursive` — workaround для CVE-2026-43620 (старые серверы)
- rsync-ssl: проверять CA verification (CVE-2026-70454)
- Не использовать `--insecure-links` — локальный opt-out всей защиты

### 4.5 Monitoring

- CVSS 9+ (PROXY spoof) — мониторить `proxy protocol` конфигурацию
- CPU load на daemon — возможно CVE-2026-70453/CVE-2026-119741 атака
- Stalled connections — CVE-2026-70464

### 4.6 Миграция альтернатив

- **openrsync** — если достаточно базового rsync протокола и важна BSD-лицензия
- **rclone** — для облачных/не-rsync протоколов, multi-threading
- **ZFS send** — для ZFS-native окружений
- **BorgBackup / restic** — для backup use cases

---

## 5. Ключевые архитектурные решения в 3.5.0

### 5.1 `secure_relative_open()` — портабельный race-safe path resolver

```
secure_relative_open(anchor_fd, path, flags)
  → per-component O_NOFOLLOW walk on held directory fds
  → follows in-tree dir symlinks (read target, walk off stack)
  → refuses '..' above anchor
  → refuses absolute symlinks
  → bounds symlink hops
```

Не требует `openat2(RESOLVE_BENEATH)` — работает на всех платформах (Linux, *BSD, macOS, Solaris) без probe/fallback. Используется для всех peer-influenceable paths в hardened mode.

### 5.2 Ownership-walk для operator paths

```
open_no_attacker_symlinks(path)
  → follows symlink only if owned by uid 0 or euid
  → refuses foreign-uid symlink at ANY component
  → applies to: --log-file, --password-file, --files-from,
    --backup-dir, --temp-dir, --link-dest, daemon motd/lock/secrets
```

### 5.3 Held-dirfd примитивы

- `open_dir_secure()` — resolve directory → held fd
- `held_dfd_for()` — cache fd per entry
- Все `do_*_at()` — rename, chmod, chown, utimes, mkdir, mknod, symlink, link, rmdir, lstat
- `secure_opendir()` → `fdopendir()` — enumeration confinement

### 5.4 Platform residuals policy

**Правило:** На современных Linux — всё исправлено. На платформах без race-safe примитива — fallback к path-based, с документированным residual'ом и `refuse options`.

Исключение: socket `bind()` без `bindat()` — refused (out-of-tree write).

---

## 6. Источники

1. **Официальная страница security advisories:** https://www.samba.org/rsync/security.html
2. **NEWS.md rsync 3.5.2** (5925 строк) — `/home/sss/git/prsync/doc/research/code/current/NEWS.md`
3. **SECURITY.md rsync 3.5.0** — `/home/sss/git/prsync/doc/research/code/current/SECURITY.md`
4. **GitHub Security Advisories:** https://github.com/RsyncProject/rsync/security/advisories
5. **CERT/CC VU#952657** — https://kb.cert.org/vuls/id/952657 (3.4.0 CVE)
6. **Trail of Bits Patch the Planet** — аудит безопасности 2026
7. **Google Cloud Vulnerability Research** — 6 CVE в 3.4.0
8. **CVE-2026-29518 / CVE-2026-43619** — Nullx3D (Batuhan Sancak), Damien Neil, Michael Stapelberg
9. **CVE-2026-43618** — Omar Elsayed (memory disclosure)
10. **CVE-2026-53790 (command injection)** — Leonid Bugaev
11. **CVE-2026-70453 (CPU DoS)** — Stuart Inglis (reported 2021 as issue #217)
12. **CVE-2026-70454 (rsync-ssl)** — Greg Kroah-Hartman
13. **CVE-2026-70455 (Zstd exhaustion)** — Filipe Casal (Trail of Bits)
14. **CVE-2026-70464 (handshake DoS)** — Chamal De Silva, Michal Ruprich (Red Hat)
15. **openrsync:** https://www.openbsd.org/ — BSD-licensed rsync implementation
16. **macOS Sequoia openrsync:** https://derflounder.wordpress.com/2025/04/06/rsync-replaced-with-openrsync-on-macos-sequoia/
17. **HN discussion:** https://news.ycombinator.com/item?id=48334854 — openrsync
18. **rclone:** https://rclone.org/
19. **rsync GitHub issues:** https://github.com/RsyncProject/rsync/issues
20. **research-01-community-criticism.md** — `/home/sss/git/prsync/doc/research/research-01-community-criticism.md`
21. **research-02-bugs-regressions.md** — `/home/sss/git/prsync/doc/research/research-02-bugs-regressions.md`

---

*Составлено на основе официальных источников rsync, GitHub Security Advisories и данных независимых исследователей.*
