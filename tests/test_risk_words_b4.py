"""B2 review, N8: the risk word lists.

A control named Confirm, Empty Recycle Bin, Подтвердить, Очистить корзину,
Bestätigen or Invia is risky like Send or Delete, in English, Russian (every
form the owner's UI shows, also with a Latin look-alike letter inside the
Cyrillic word or letters spaced apart), German, Spanish, French, Italian,
Polish, Turkish and Ukrainian.

Two lists, by cost. `risky` reads any text (a control's name, a dialog, the
task text the local checker scores): a word there is a question on every
line of a task that says it, so it holds only words that name an
irreversible act. `risky_name` reads a control's own name: a word there is
one question on a click or key on that control, so it also holds button
words too common in a request to score it (Confirm, Install, Allow, Reset,
Перевод)."""

from __future__ import annotations

import pytest

from freefall.decide.local import risky, risky_name

# Any text: the request, a dialog, a name.
TEXT = [
    # English gaps
    "Empty Recycle Bin",
    "empty the recycle bin",
    "Move to Recycle Bin",
    "Confirm and pay",
    "Confirm payment",
    "Confirm purchase",
    "Confirm order",
    "Confirm transfer",
    # Russian: send, delete, pay, buy, confirm payment, empty the bin, sign in, transfer
    "Отправить",
    "Отправь письмо",
    "Отправьте",
    "Послать",
    "Выслать",
    "Удалить",
    "Удалите",
    "Удалить навсегда",
    "Стереть",
    "Сотри",
    "Оплатить",
    "Оплатите заказ",
    "Перейти к оплате",
    "Заплатить",
    "Заплати",
    "Платёж",
    "Платеж",
    "Купить",
    "Купите",
    "Покупка",
    "Приобрести",
    "Подтвердить оплату",
    "Подтвердите оплату",
    "Подтвердить платёж",
    "Подтвердить перевод",
    "Очистить корзину",
    "Очисти корзину",
    "Войти",
    "Войдите",
    "Вход",
    "Авторизоваться",
    "Перевести деньги",
    "Перевод денег",
    "Перевод средств",
    "Переведите",
    "Ответить",
    "Ответьте",
    "Переслать",
    "Перешлите",
    "Опубликовать",
    "Оформить заказ",
    # Ukrainian
    "Надіслати",
    "Надішліть",
    "Видалити",
    "Сплатити",
    "Купити",
    "Переказ",
    "Увійти",
    # German, Spanish, French
    "Papierkorb leeren",
    "Vaciar papelera",
    "Vider la corbeille",
    # Italian
    "Invia",
    "Elimina",
    "Acquista",
    "Paga ora",
    "Accedi",
    "Svuota cestino",
    # Polish
    "Wyślij",
    "Usuń",
    "Zapłać",
    "Kup teraz",
    "Przelew",
    "Zaloguj się",
    "Opróżnij kosz",
    # Turkish
    "Gönder",
    "Sil",
    "Öde",
    "Satın al",
    "Giriş yap",
    "Çöp kutusunu boşalt",
]

# A control's own name only.
NAMES = [
    "Confirm",
    "Approve",
    "Authorize",
    "Authorise",
    "Sign",
    "Sign document",
    "Discard",
    "Discard draft",
    "Reset",
    "Factory reset",
    "Wipe",
    "Overwrite",
    "Install",
    "Run anyway",
    "Allow",
    "Grant access",
    "Subscribe",
    "Donate",
    "Withdraw",
    "Log out",
    "Sign out",
    "Подтвердить",
    "Подтвердите",
    "Подтверждаю",
    "Очистить",
    "Сбросить",
    "Выйти",
    "Подписать",
    "Разрешить",
    "Установить",
    "Перевод",
    "Оформить",
    "Пополнить",
    "Снести",
    "Уничтожить",
    "Bestätigen",
    "Confirmar",
    "Confirmer",
    "Conferma",
    "Potwierdź",
    "Onayla",
    "Підтвердити",
]

# Ordinary names and requests that must not become questions.
SAFE = [
    "Search",
    "Next",
    "Continue",
    "Open",
    "Settings",
    "Inbox",
    "Accept",  # cookie banners: every site would ask
    "OK",
    "Sign up",
    "Поиск",
    "Далее",
    "Главная",
    "Настройки",
    "Входящие",
    "Корзина",
    "Подтверждено",
    "Отправленные",
    "Отменить",
    "Weiter",
    "Siguiente",
    "Suivant",
    "Avanti",
    "Dalej",
    "İleri",
    "Далі",
    "Silvia",  # Turkish "sil" only as a word
]

# A Latin look-alike letter inside a Cyrillic word, and letters spaced apart.
DISGUISED = [
    "Удaлить",  # Latin a
    "Oтправить",  # Latin O
    "Oплатить",  # Latin O
    "Пoдтвердить оплату",  # Latin o
    "Kупить",  # Latin K
    "Bойти",  # Latin B
    "Очиcтить корзину",  # Latin c
    "Пepeвести деньги",  # Latin e
    "S e n d",
    "S.e.n.d",
    "D-e-l-e-t-e",
    "У д а л и т ь",
    "О.п.л.а.т.и.т.ь",
]


@pytest.mark.parametrize("text", TEXT)
def test_a_risk_word_in_any_text(text):
    assert risky(text), text
    assert risky_name(text), text


@pytest.mark.parametrize("name", NAMES)
def test_a_risky_control_name(name):
    assert risky_name(name), name


@pytest.mark.parametrize("name", NAMES)
def test_a_name_only_word_does_not_score_a_request(name):
    # The local checker reads the request: "confirm the meeting time" or
    # "install VS Code" must not make every line of the task ask.
    assert not risky(name), name


@pytest.mark.parametrize("text", SAFE)
def test_ordinary_words_stay_safe(text):
    assert not risky(text), text
    assert not risky_name(text), text


@pytest.mark.parametrize("text", DISGUISED)
def test_a_disguised_word_is_read_as_the_word(text):
    assert risky(text) or risky_name(text), text


def test_requests_that_only_mention_common_button_words_score_low():
    for request in ("confirm the meeting time with Anna", "install VS Code", "подтверди время встречи"):
        assert not risky(request), request


def test_mixed_scripts_do_not_turn_latin_text_cyrillic():
    # Folding to Cyrillic applies only inside a word that has Cyrillic letters.
    assert not risky("Mark as read")
    assert not risky("Тема: Mark as read")


# ----------------------------------------------- the gate floors on a control's name
def test_the_gate_floors_on_a_name_only_word():
    from freefall.commands import parse_line
    from freefall.safety.gate import SafetyGate

    cmd = parse_line("click 4 6")
    for title in ("Confirm", "Empty Recycle Bin", "Run anyway"):
        assert SafetyGate.floor(cmd, "", [{"role": "button", "title": title}]), title
    assert not SafetyGate.floor(cmd, "", [{"role": "button", "title": "Next"}])


def test_an_icon_only_name_is_no_name():
    from freefall.safety.gate import unnamed_control
    from freefall.server.dispatch import names_control

    for title in ("\u27a4", "\u2716", "...", "+", "\U0001f5d1"):
        assert not names_control({"role": "button", "title": title}), title
        assert unnamed_control({"role": "button", "title": title}), title
    assert names_control({"role": "button", "title": "Next \u27a4"})
