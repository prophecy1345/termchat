# Warrant canary

English version: [canary.md](canary.md). Решение: [ADR-081](adr/081-warrant-canary.ru.md).

[termchat.app/canary.txt](https://termchat.app/canary.txt) — заявление с датой о relay.termchat.app, подписанное `termchat sign` и обновляемое каждый месяц. Здесь написано, как его проверить и как оператор его обновляет. Обновление идёт средствами самого termchat.app: напоминание приходит в чат, ответ — в том же чате, следом подпись.

## Проверка

```sh
curl -sO https://termchat.app/canary.txt
termchat verify canary.txt
```

`verify` работает без сети и возвращает **6** для верной подписи незнакомым ключом. Проверьте три вещи:

1. Напечатанный отпечаток — ключ canary: `10422 63112 96412 43123 36994 56792` (он же на [странице приватности](https://termchat.app/ru/privacy/) и в [self-host.ru.md](self-host.ru.md)).
2. Строка `Date:` — этот или прошлый месяц, и сегодня не позже `Next update:`.
3. Все четыре пронумерованные строки на месте.

Если что-то из трёх не сходится, считайте canary остановленным: одно из четырёх утверждений больше не верно. Код **7** значит, что текст или подпись изменены.

Строка `Latest release commit:` — коммит тега версии relay. До этого выпуска его не существовало, поэтому подписать canary на месяцы вперёд нельзя. Сравните с `git rev-parse v<версия>^{commit}` в клоне репозитория.

## Что он говорит и чего не может

Четыре утверждения — об операторе relay.termchat.app: ни ордера или решения суда на его данные, ни запрета на разглашение, ни просьбы изменить relay или приложения, ни просьбы отдать ключ. Canary работает, только пока оператор перестаёт его обновлять, когда одно из этого случилось. Может ли запрет на разглашение заодно обязать обновлять, суды не решили, и в разных странах по-разному. Canary не поймает хостинг, который действует без оператора, и ничего нового не говорит о метаданных: см. [модель угроз](threat-model.ru.md).

## Для оператора: как идёт обновление

Всё работает на собственном компьютере оператора, никогда не на сервере relay (изъятый сервер не должен содержать ключ canary), тем, что уже есть: daemon termchat для отдельной identity canary, `scripts/canary.sh` и системный планировщик, который запускает его раз в день: launchd на macOS, таймер systemd на Linux.

1. Каждый день в 10:00 планировщик запускает `scripts/canary.sh`. Если компьютер спал или был выключен, запуск будет один раз, когда он снова работает.
2. Если canary этого месяца уже подписан или в этом месяце ты ответил «нет», скрипт на этом заканчивает.
3. Иначе он узнаёт версию relay у самого relay (заголовок `x-termchat-version`, ADR-010), находит коммит этого тега и собирает текст месяца.
4. Identity canary присылает тебе весь текст в чат с ней через `termchat ask`. Выглядит примерно так:

   ```
   Time to renew the relay canary. Answer yes only if all four lines below are still true; no means it is not renewed this month.

   relay.termchat.app warrant canary
   ...
   To approve, send: yes f4bc2801e9029d71
   To decline, send: no f4bc2801e9029d71
   ```

   Десктоп и Android показывают два ответа двумя кнопками под сообщением.

5. Прочитай четыре строки. Ответь в том же чате с **основного устройства** (того, на котором создана identity; привязанное не считается): кнопкой или строкой.
   - `yes КОД`: все четыре по-прежнему верны. Скрипт подписывает текст, пишет `site/public/canary.txt`, коммитит и пушит в `main`. GitHub Pages публикует через несколько минут. Identity canary отвечает «Signed and pushed».
   - `no КОД`: одно из четырёх больше не верно, или ты не хочешь подписывать. В этом месяце ничего не подписывается и больше ничего не спрашивается до 1-го числа следующего. 7-го canary устаревает, и это и есть сообщение. Объяснять ничего и нигде не нужно.
   - Нет ответа за 23 часа: вопрос закрывается, на следующий день скрипт спросит снова.

Код меняется с каждым вопросом. Ответ со старым кодом ничего не делает.

### Правила для оператора

- Не подписывай canary, в котором не уверен. Сомневаешься — отвечай «нет»: опоздавший canary лучше ложного.
- Никогда не автоматизируй ответ. Скрипт, который говорит «да», держит canary живым, когда ты уже не можешь говорить, и в этом его смысл теряется.
- Если утверждение стало ложным и сказать об этом можно, вместо остановки можно руками убрать эту строку в следующем canary. Строки не переформулируй.

## Настройка

Один раз на компьютере, где будет ключ canary, в этом порядке: терминальное приложение в шаге 2 и daemon в шаге 4 не могут держать identity одновременно. Шаги 1–3 везде одинаковые, шаг 4 зависит от системы. Замени `Owner` на то, как identity canary называет твой контакт (`TERMCHAT_HOME=~/.termchat-canary termchat contacts --password-file ~/.termchat-canary/pw`).

### 1. Identity canary

```sh
mkdir -m 700 ~/.termchat-canary
openssl rand -base64 32 > ~/.termchat-canary/pw
chmod 600 ~/.termchat-canary/pw
TERMCHAT_HOME=~/.termchat-canary termchat init --nickname relay-canary --password-file ~/.termchat-canary/pw
```

Это новая identity, больше ни для чего. Не привязывай её к другим устройствам.

### 2. Ты — её единственный контакт

В своём приложении создай приглашение (**Ctrl+O** в терминале, **Invite** на десктопе, **Your invite** на Android). Затем:

```sh
TERMCHAT_HOME=~/.termchat-canary termchat add 'INVITE' --password-file ~/.termchat-canary/pw
```

Прими запрос на основном устройстве. Затем сверь в обе стороны: открой `TERMCHAT_HOME=~/.termchat-canary termchat`, нажми **Ctrl+F** на своём контакте, сравни номер безопасности с тем, что показывает телефон, и нажми **v**. То же на телефоне. `ask` говорит только со сверенным контактом.

Запиши отпечаток для сайта; его печатает `verify`:

```sh
echo test | TERMCHAT_HOME=~/.termchat-canary termchat sign --password-file ~/.termchat-canary/pw | termchat verify
```

### 3. Клон, который может пушить

```sh
git clone git@github.com:prophecy1345/termchat.app.git ~/.termchat-canary/repo
```

Отдельный клон, чтобы скрипт не трогал рабочую копию, которую ты правишь.

### 4. Daemon и ежедневный запуск

Две службы: daemon identity canary, работает всегда, и ежедневный запуск скрипта. Daemon запущен с `--allow-sign`: любой процесс твоего пользователя может получать подписи этой identity без пароля. Файл с паролем рядом даёт то же самое, так что нового риска нет; поэтому эта identity подписывает canary и ничего больше.

Содержимое файлов одинаковое для обоих языков, оно в [английской версии](canary.md#4-the-daemon-and-the-daily-run).

#### macOS: launchd

Два файла: `~/Library/LaunchAgents/app.termchat.canary-daemon.plist` и `~/Library/LaunchAgents/app.termchat.canary.plist`. Замени в них `you` на имя пользователя; путь к termchat проверь через `command -v termchat`. Загрузи оба и сразу запроси первый canary:

```sh
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.termchat.canary-daemon.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.termchat.canary.plist
launchctl kickstart gui/$(id -u)/app.termchat.canary
```

#### Linux: пользовательские юниты systemd

Три файла в `~/.config/systemd/user/`: `termchat-canary-daemon.service`, `termchat-canary.service` и `termchat-canary.timer`. `%h` в них — домашняя папка. `scripts/install.sh` ставит termchat в `~/.local/bin`, пакет дистрибутива — в `/usr/bin`; проверь через `command -v termchat`.

`Persistent=true` в таймере выполняет пропущенную проверку, когда компьютер снова включён. У службы `oneshot` по умолчанию нет тайм-аута запуска, так что скрипт может ждать ответа 23 часа. Включи обе и сразу запроси первый canary:

```sh
systemctl --user daemon-reload
systemctl --user enable --now termchat-canary-daemon.service termchat-canary.timer
systemctl --user start --no-block termchat-canary.service
```

Пользовательские юниты работают, пока ты вошёл в систему. Чтобы они работали и после выхода и запускались при загрузке, один раз выполни `loginctl enable-linger $USER`.

#### Windows

`termchat daemon` нужен Unix-сокет, на Windows он не работает. Выполни шаги для Linux внутри WSL 2 с включённым systemd (`[boot] systemd=true` в `/etc/wsl.conf`). WSL может останавливаться, когда терминал закрыт; `Persistent=true` догонит пропущенную проверку при следующем запуске.

### Если что-то не так

- **Вопрос не приходит.** `pgrep -fl "termchat daemon"` должен показать daemon canary. Ошибки скрипта: на macOS в `~/.termchat-canary/canary.log`, на Linux в `journalctl --user -u termchat-canary`. После обновления termchat перезапусти daemon: на macOS `launchctl kickstart -k gui/$(id -u)/app.termchat.canary-daemon`, на Linux `systemctl --user restart termchat-canary-daemon`.
- **«the relay did not give its version».** Лежит relay или сеть; завтрашний запуск попробует снова.
- **Пуш не прошёл.** Коммит остался в `~/.termchat-canary/repo`; почини доступ и выполни `git -C ~/.termchat-canary/repo pull --rebase && git -C ~/.termchat-canary/repo push`. В этом месяце скрипт больше не спросит: файл в клоне уже подписан.
- **Ответил «нет» по ошибке.** Удали `~/.termchat-canary/canary-declined-ГГГГ-ММ` и снова запусти проверку: последняя команда шага 4 для твоей системы.
