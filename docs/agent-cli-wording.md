# Agent devices: shared wording

The words for a server's permissions on all three surfaces: the server's page on the phone, the Mac's list of servers
and `bridgey grants`. Change them here first, then in every place. No em dashes.

A machine that runs the `bridgey` command is a **server**. **Agent** is only for what an AI agent sends or asks, as in
the phone's two notification channels. The same line is read on a phone, on a Mac and in a terminal, so it says "your
phone", never "this phone".

## Page and tabs

| Key | English | Russian |
| --- | --- | --- |
| page | Devices and permissions | Устройства и разрешения |
| section | What this server can do | Что может этот сервер |
| tab.permissions | Permissions | Разрешения |
| tab.activity | Activity | Действия |
| agent.badge | Server | Сервер |
| agent.subtitle | bridgey command on %1$s | Команда bridgey на %1$s |
| mac.section | Servers paired with %1$s | Серверы, связанные с %1$s |
| mac.note | Permissions live on the phone. Changes here apply there. | Разрешения хранятся на телефоне. Изменения здесь применяются там. |
| export | Export activity | Экспортировать действия |
| clear | Clear activity | Очистить действия |
| empty | Nothing yet | Пока ничего |

The phone's page has no title of its own since 27 December 2026: the server's name is its heading.

## Grants

| Grant | English | Detail (English) | Russian | Detail (Russian) |
| --- | --- | --- | --- | --- |
| `files` | Send you files | To Download/Bridgey/%1$s | Отправлять вам файлы | В Download/Bridgey/%1$s |
| `clipboard` | Set your clipboard | Text it copies lands on your phone | Менять ваш буфер обмена | Скопированный им текст попадает на ваш телефон |
| `clipboard_request` | Ask for your clipboard | You tap Send each time | Запрашивать ваш буфер обмена | Каждый раз вы нажимаете «Отправить» |
| `notify` | Send you notifications | In Agent messages | Присылать вам уведомления | В канале «Сообщения агентов» |
| `ask` | Ask you questions | In Agent questions, with answer buttons | Задавать вам вопросы | В канале «Вопросы агентов», с кнопками ответа |
| `ring` | Ring your phone | Stops by itself after 60 seconds | Звонить на ваш телефон | Сам замолкает через 60 секунд |
| `battery` | See battery | Level and charging | Видеть заряд батареи | Уровень и зарядка |
| `codes` | Read codes | One-time codes your Mac finds in messages and mail | Читать коды | Одноразовые коды, которые Mac находит в сообщениях и почте |
| `codes_detect` | Detect codes | Reads your code messages when no other device is reading | Находить коды | Читает сообщения с кодами, когда их не читает ни одно другое устройство |
| `notifications` | Read your notifications | Current notifications allowed by the phone; read only | Читать ваши уведомления | Текущие уведомления, разрешённые телефоном; только чтение |

## States and windows

| Key | English | Russian |
| --- | --- | --- |
| state.on | On | Вкл. |
| state.off | Off | Выкл. |
| state.waiting | Waiting for you | Ждёт вашего решения |
| until.time | On until %1$s | Вкл. до %1$s |
| until.forever | On until you turn it off | Вкл., пока вы не выключите |
| window.1h | For 1 hour | На 1 час |
| window.today | Today | Сегодня |
| window.7d | 7 days | 7 дней |
| window.forever | Until I turn it off | Пока не выключу |
| window.ask | How long? | Надолго? |

`today` ends at midnight on the phone. `bridgey grants` prints the same titles and states, in English.

## Activity and the Mac's list of servers

Action titles and outcomes in the Activity tab (phone and Mac), and the Mac's extra labels.

| Key | English | Russian |
| --- | --- | --- |
| mac.online | Online | В сети |
| mac.offline | Offline | Не в сети |
| mac.lastKnown | %1$s is not connected. This is the last state it sent. | %1$s не подключён. Это последнее состояние, которое он прислал. |
| mac.waiting.one | %1$s is waiting for you | %1$s ждёт вашего ответа |
| mac.waiting | %1$d servers are waiting for you | Ваш ответ нужен серверам: %1$d |
| mac.forget | To forget a server, open it in Bridgey on %1$s and choose Forget in its menu. | Чтобы забыть сервер, откройте его в Bridgey на %1$s и выберите «Забыть» в меню. |
| mac.pending | Changing on %1$s | Меняем на %1$s |
| mac.show | Show permissions and activity | Показать разрешения и действия |
| mac.hide | Hide permissions and activity | Скрыть разрешения и действия |
| activity.pair | Paired | Сопряжён |
| activity.grant.change | Permission changed | Разрешение изменено |
| activity.grant.request | Asked for permission | Запросил разрешение |
| activity.grant.expired | Permission ended | Срок разрешения истёк |
| activity.notify | Sent a notification | Отправил уведомление |
| activity.ask | Asked a question | Задал вопрос |
| activity.answer | Got your answer | Получил ваш ответ |
| activity.ring | Rang your phone | Звонил на ваш телефон |
| activity.ping | Checked the connection | Проверил связь |
| activity.battery | Saw battery | Увидел заряд батареи |
| activity.clipboard.set | Set your clipboard | Изменил ваш буфер обмена |
| activity.clipboard.request | Asked for your clipboard | Запросил ваш буфер обмена |
| activity.files.receive | Sent you files | Отправил вам файлы |
| activity.codes.read | Read the code from %1$s | Прочитал код от %1$s |
| activity.codes.read.any | Read a code | Прочитал код |
| activity.codes.detect | Read a code message | Прочитал сообщение с кодом |
| activity.notifications.read | Read notifications | Прочитал уведомления |
| activity.forget | Forgotten | Забыт |
| activity.count | ×%1$d | ×%1$d |
| activity.outcome.answered | Answered: %1$s | Ответ: %1$s |
| activity.outcome.declined | Declined | Отклонено |
| activity.outcome.dismissed | Dismissed | Закрыто |
| activity.outcome.expired | Expired | Истекло |
| activity.outcome.rate_limited | Too many requests | Слишком много запросов |
| activity.outcome.not_granted | Not allowed | Не разрешено |
| activity.outcome.invalid | Refused, not a valid request | Отклонено: неверный запрос |

## Channels and prompts on the phone

| Key | English | Russian |
| --- | --- | --- |
| channel.messages | Agent messages | Сообщения агентов |
| channel.questions | Agent questions | Вопросы агентов |
| from | Says it is from %1$s | Называет себя: %1$s |
| request.title | %1$s asks for: %2$s | %1$s просит: %2$s |
| clipboard.title | %1$s wants your clipboard | %1$s просит ваш буфер обмена |
| clipboard.send | Send | Отправить |
| clipboard.deny | Deny | Отклонить |
| presets | Start with | Начать с |
| preset.messages | Messages and questions | Сообщения и вопросы |
| preset.files | Files | Файлы |
| preset.find | Find my phone | Найти телефон |
| invite.title | Pair a device away from this network | Подключить устройство вне этой сети |
| invite.paste | Paste the link from bridgey pair | Вставьте ссылку из bridgey pair |
