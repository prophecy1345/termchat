<p align="center"><img src="docs/logo/termchat-mark-dark.svg" alt="логотип termchat.app" width="160"></p>

<p align="center">
<a href="https://github.com/prophecy1345/termchat.app/releases/latest"><img src="https://img.shields.io/github/v/release/prophecy1345/termchat.app?style=for-the-badge&labelColor=181825&color=cba6f7&label=release&logo=github&logoColor=cdd6f4" alt="release"></a>
<a href="https://github.com/prophecy1345/termchat.app/commits/main"><img src="https://img.shields.io/github/last-commit/prophecy1345/termchat.app?style=for-the-badge&labelColor=181825&color=94e2d5&label=commit&logo=git&logoColor=cdd6f4" alt="last commit"></a>
<a href="https://termchat.app/ru/docs/"><img src="https://img.shields.io/badge/docs-read-89b4fa?style=for-the-badge&labelColor=181825&logo=readthedocs&logoColor=cdd6f4" alt="docs"></a>
<a href="https://play.google.com/store/apps/details?id=app.termchat"><img src="https://img.shields.io/badge/google%20play-get-a6e3a1?style=for-the-badge&labelColor=181825&logo=googleplay&logoColor=cdd6f4" alt="google play"></a>
<a href="https://www.reddit.com/r/termchat_app/"><img src="https://img.shields.io/badge/r%2Ftermchat__app-join-fab387?style=for-the-badge&labelColor=181825&logo=reddit&logoColor=cdd6f4" alt="reddit"></a>
<a href="https://github.com/sponsors/prophecy1345"><img src="https://img.shields.io/badge/sponsor-%E2%99%A5-f38ba8?style=for-the-badge&labelColor=181825&logo=githubsponsors&logoColor=f38ba8" alt="sponsor"></a>
<a href="https://www.patreon.com/termchat_app"><img src="https://img.shields.io/badge/patreon-support-f38ba8?style=for-the-badge&labelColor=181825&logo=patreon&logoColor=f38ba8" alt="patreon"></a>
</p>

# termchat.app

English: [README.md](README.md).

Приватный мессенджер для людей, серверов и скриптов: на компьютере, Android
и в терминале. Сквозное шифрование, встроенный Tor, без аккаунтов.
Сайт: [termchat.app](https://termchat.app/ru/).

- **Без телефона, email и имени.** Вы — пара ключей и ник, который выбираете
  сами; контакты появляются только по приглашению.
- **Ваши серверы — тоже контакты.** `termchat ask` держит деплой, пока вы не
  ответите «да» с телефона, `watch` сообщит, что машина замолчала, `run`
  пришлёт код выхода.
- **Relay почти ничего не знает.** Он хранит анонимные очереди шифртекста, а не
  то, кто с кем говорит. Свой relay — один бинарник, по желанию с onion-адресом.

```sh
brew install prophecy1345/tap/termchat    # или: curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sh
```

<p align="center"><img src="docs/demo/demo.gif" alt="демо termchat.app: два терминала переписываются, сверяют номер безопасности, termchat ask ждёт «да»" width="800"></p>

<table>
<tr>
<td width="50%" valign="top"><img src="site/public/preview.png" alt="termchat.app в терминале"></td>
<td width="50%" valign="top"><img src="site/public/desktop.png" alt="приложение для компьютера"></td>
</tr>
</table>

<p align="center">
<img src="site/public/phone-list.jpg" alt="Android: список чатов" width="220">
<img src="site/public/phone-chat.jpg" alt="Android: чат" width="220">
</p>

**Статус: готов к работе и растёт новыми функциями.** Криптография —
[vodozemac](https://github.com/matrix-org/vodozemac) (Olm и Megolm: рукопожатие в
стиле X3DH и Double Ratchet, та же схема, что в Signal и Matrix), аудит в 2022 году,
не самописная. Больше 25 внутренних ревью безопасности, опубликованы с находками и
исправлениями в [docs/security](docs/security/); независимого аудита пока нет.
Сравнение с Signal, SimpleX, Session и Briar:
[termchat.app/ru/compare](https://termchat.app/ru/compare/).

Что внутри: текст, документы до 25 МиБ, маленькие приватные группы с каналами и
одна личность на четырёх устройствах.

termchat.app — бесплатный некоммерческий проект с открытым кодом, который создаётся и
поддерживается как личное хобби. В нём нет рекламы, подписок, платных функций и
монетизации. Любой может запустить свой relay-сервер.

## Минималистичный настолько, насколько хочешь

Всё сверх обычной переписки вы включаете сами, а не учитесь его не замечать.
Чего вы не используете, того нет на экране: ни пустых вкладок, ни лишних
кнопок, ни баннеров «попробуй», и обновление не добавляет ничего, о чём вы не
просили. У двоих на одной версии может быть горстка контактов или рабочее
место на весь день. Подробнее в [манифесте](https://termchat.app/ru/manifesto/).

## Всё — контакт

В termchat.app с вами говорит только одна сущность — контакт. Тот, кого вы
добавили по приглашению, со своими ключами и номером безопасности, который
можно сверить. Друг — контакт. Сервер, который пишет, что резервная копия
не сделалась (`termchat send`, `page`, `hook`), — тоже контакт, как и ваш
собственный бот, который отвечает моделью ИИ ([Свой ИИ-бот](docs/guide/scripts.ru.md#свой-ии-бот)).
Группа — несколько контактов в одной комнате, только по приглашению.

Единственное исключение необязательно и выключено, пока вы его не добавите:
[AI-контакт](docs/guide/ai.ru.md) обращается прямо к выбранному вами endpoint
модели. Это не человек и не сквозное шифрование, и провайдеру уходит только
то, что вы отправили в его чате.

Поэтому здесь нет платформы для ботов, публичных каналов, каталога и поиска: до вас
не достучится никто, кого вы не впустили. А у каждого контакта одни и те же
инструменты: сверка, тишина, блокировка, жалоба, исчезающие сообщения и то
же шифрование.

## От чего защищает, а от чего нет

Цель не «невозможно взломать», а «взламывать сервер бессмысленно».

**Защищено**
- Содержимое сообщений — от провайдера, Wi-Fi, оператора relay и того, кто изымет
  сервер: на relay только шифртекст.
- Старые сообщения, если ключ утечёт позже (forward secrecy), и новые, когда
  атакующий потеряет доступ (post-compromise security).
- Подмена, повтор и перестановка сообщений; пропавшие сообщения обнаруживаются и
  показываются.
- Выдача себя за другого: один раз сверьте с собеседником номер безопасности (Ctrl+F).
- Ваш IP-адрес — от relay и провайдера, когда включён Tor.
- Данные на диске: всё зашифровано вашим паролем (Argon2id).

**Частично**
- **Метаданные.** Relay знает анонимные очереди, а не людей: ни ключей, ни
  отправителей, ни графа «кто кому пишет» (ADR-023). Он всё ещё видит, когда в
  очередь пишут и когда её читают, а по времени очереди можно связать, и размер
  сообщения, округлённый до 512 / 4096 / 16384 байт. У каждого контакта своё
  соединение; без Tor их связывает ваш IP-адрес. Ники ему не видны.
- **Человек у вашего разблокированного компьютера.** Автоблокировка через 1–30 минут
  без действий (по умолчанию 5), Ctrl+K — заблокировать сразу, исчезающие сообщения, чаты без истории.
- **Принуждение выдать пароль.** Пароль под принуждением молча стирает всё. Он не
  поможет, если диск скопировали заранее; код открыт; уничтожение данных после
  изъятия может быть преступлением там, где вы живёте.
- **Потеря устройства.** Только при наличии резервной копии (Ctrl+P, b).

**Не защищено**
- Вредоносное ПО, кейлоггер, скомпрометированный терминал или ОС.
- Глобальный наблюдатель, сопоставляющий время трафика (Tor от этого не спасает).
- Ключи в swap и файле гибернации: включите шифрование диска средствами ОС.
- На Windows: нет защиты от core dump и прав `0600` на файлы (только Unix); файл
  состояния всё равно зашифрован вашим паролем.

Подробно: [docs/threat-model.ru.md](docs/threat-model.ru.md).

## Установка

```sh
brew install prophecy1345/tap/termchat                       # macOS, Linux
curl -fsSL https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.sh | sh
```

```powershell
irm https://raw.githubusercontent.com/prophecy1345/termchat.app/main/scripts/install.ps1 | iex   # Windows
```

Затем запустите `termchat`. Приложение для компьютера (`TERMCHAT_GUI=1` перед
`sh` или `brew install prophecy1345/tap/termchat-gui`), APK для Android, архивы
вручную и как проверить, что загрузка подлинная, — в разделе
[Установка](docs/guide/install.ru.md).

## Документация

Руководство пользователя — на **[termchat.app/ru/docs](https://termchat.app/ru/docs/)**,
те же страницы лежат в [docs/guide](docs/guide/):

- [Установка](docs/guide/install.ru.md) · [Первый запуск](docs/guide/first-run.ru.md) ·
  [Контакты](docs/guide/contacts.ru.md) · [Сообщения](docs/guide/messages.ru.md) ·
  [Устройства](docs/guide/devices.ru.md) · [AI-контакт](docs/guide/ai.ru.md)
- [Терминал](docs/guide/terminal.ru.md) · [Приложение для компьютера](docs/guide/desktop.ru.md) ·
  [Android](docs/guide/android.ru.md) · [Tor и мосты](docs/guide/tor.ru.md)
- [Копии, блокировка, стирание](docs/guide/safety.ru.md) ·
  [Настройки и данные](docs/guide/settings.ru.md) ·
  [Скрипты и серверы](docs/guide/scripts.ru.md) ·
  [Свой relay](docs/self-host.ru.md) · [Если что-то не так](docs/guide/trouble.ru.md)

В клиенте для терминала **?** показывает клавиши, а **Ctrl+P**, **m** открывает
то же руководство (на английском).

Запустите `termchat watch` на двух хостах, чтобы получить личное сообщение,
если сервер замолчит. [Как настроить наблюдение](docs/guide/scripts.ru.md#получить-сообщение-когда-сервер-замолчит)

Используйте `termchat ask`, чтобы скрипт или задача CI ждали подтверждения от
проверенного контакта. [Как настроить подтверждение](docs/guide/scripts.ru.md#запросить-подтверждение-перед-шагом-скрипта)

Оберните задачу cron в `termchat run`, чтобы по её окончании получить код
выхода, длительность и последние строки вывода. [Сообщить, чем закончилась команда](docs/guide/scripts.ru.md#сообщить-чем-закончилась-команда)

С `termchat ask-secret` скрипт получает пароль или токен от проверенного
контакта, и тот нигде не лежит в файле. [Запросить у человека секрет](docs/guide/scripts.ru.md#запросить-у-человека-секрет)

Дайте агенту кода (Claude Code, Codex и другим) пейджер через `termchat mcp`:
он сообщит на телефон, что задача готова, или спросит «да или нет» и подождёт.
[Пейджер для агентов кода](docs/guide/scripts.ru.md#пейджер-для-агентов-кода)

Получайте уведомления из GitHub Actions или другого CI и подтверждайте
выкладку, не храня личность в секретах CI.
[CI через SSH](docs/guide/scripts.ru.md#из-github-actions-или-другого-ci)

Отправляйте отчёты в приватную группу и читайте ответы в JSON из скрипта.
[Как использовать группы в скриптах](docs/guide/scripts.ru.md#приватные-группы)

## Публичный relay

| | |
|---|---|
| Напрямую | `wss://relay.termchat.app/` |
| Через Tor | `ws://rgisnh6oixs4usvi544poxwzxstbxls74x4mtzlwl4a55uuncrpolpad.onion/` |

Он хранит только то, что перечислено в [docs/self-host.ru.md](docs/self-host.ru.md#что-хранит-relay),
не ведёт журнал доступа и не стоит за Cloudflare или другим прокси, который
расшифровывает TLS. Старый адрес `wss://chat.46-224-214-19.sslip.io/` ведёт на тот же relay
и продолжает работать у тех, кто настроил клиент с ним.

## Свой relay

См. [docs/self-host.ru.md](docs/self-host.ru.md): Docker с Caddy или один статический
бинарник с systemd, плюс onion-адрес через Tor.

## Правила использования

termchat.app — для приватного общения. Он **не** предназначен для торговли людьми, оружием
или наркотиками, подготовки насилия или склонения к самоповреждению, и такое
использование запрещено. Мы не сканируем сообщения: со сквозным шифрованием это не
работает и было бы бэкдором для всех. Вместо этого termchat.app не даёт такой деятельности
охвата: нет поиска пользователей, каталога, публичных каналов и рассылок, незнакомцы
попадают в «запросы», любого можно заблокировать (Ctrl+B) и пожаловаться на него
оператору relay (Ctrl+X). См. [ADR-006](docs/adr/006-abuse-and-reports.ru.md).

**Что оператор relay может выдать:** анонимные очереди и время, когда в каждую
писали и когда её читали, недоставленный шифртекст (не старше 14 дней) и жалобы,
которые пользователи сами отправили. Не содержимое сообщений, не ники, не то, кто
с кем переписывается, и не историю IP (ADR-023).

**Нужна помощь прямо сейчас?** На https://findahelpline.com есть телефоны доверия
любой страны.

## Документы

- [Руководство пользователя](docs/guide/) · [Модель угроз](docs/threat-model.ru.md) ·
  [Протокол](docs/protocol.ru.md) · [Свой relay](docs/self-host.ru.md)
- [Решения (ADR)](docs/adr/): каждое решение по протоколу и безопасности и его цена.
- [Вопросы и идеи: GitHub Discussions](https://github.com/prophecy1345/termchat.app/discussions) ·
  [Как участвовать](CONTRIBUTING.md) · [Как сообщить об уязвимости](SECURITY.md) (на английском)

## Поддержать проект

termchat.app бесплатный, без рекламы и платных функций. Если хотите помочь, [поддержите его на GitHub](https://github.com/sponsors/prophecy1345) или [на Patreon](https://www.patreon.com/termchat_app):
его делает один человек, и пожертвования позволяют мне продолжать над ним работать и оплачивают публичный relay,
сертификаты для подписи приложений, а когда-нибудь и независимый аудит безопасности. Спонсоры не получают в приложении ничего сверх остальных.

## Лицензия

AGPL-3.0-or-later. Если вы запускаете изменённый relay как сервис, вы обязаны
опубликовать свои изменения.
