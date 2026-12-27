"""Spelling through the API (ADR 0016): cards built from a word's Russian meaning with letter
tiles; which words, and how well each is spelled, by a short ladder (ADR 0026)."""

from collections.abc import Mapping
from datetime import UTC, datetime, timedelta
from typing import Any

from fastapi.testclient import TestClient
from sqlalchemy import func, select
from sqlalchemy.orm import Session

from app.models import ReviewAttempt
from tests.support import Play, at, cards, finish, headword_of, spell, spell_today

DAY0 = datetime(2026, 11, 2, 9, 0, tzinfo=UTC)
STUDY = {"kind": "study", "deck_id": "a1-a2"}
SPELLING = {"kind": "spelling", "deck_id": "a1-a2"}


def start_spelling(client: TestClient, moment: datetime = DAY0) -> Any:
    return client.post("/api/sessions", json=SPELLING, headers=at(moment))


def answer(client: TestClient, session: dict[str, Any], exercise_id: str, built: str) -> Any:
    return client.post(
        f"/api/sessions/{session['id']}/attempts",
        json={"exercise_id": exercise_id, "response": spell(built)},
        headers=at(DAY0),
    )


def word_at(session: dict[str, Any], index: int) -> str:
    """The word behind a spelling card, read from the stored plan (a card never shows it)."""
    return headword_of(session["id"], session["exercises"][index]["id"])


def typo(word: str) -> str:
    """The word with its first two letters swapped: a miss."""
    return word[1] + word[0] + word[2:]


def progress(client: TestClient) -> dict[str, Any]:
    report: dict[str, Any] = client.get("/api/progress", headers=at(DAY0)).json()
    return report


def test_the_lesson_is_cards_only_and_spelling_is_a_session_of_its_own(
    client: TestClient, play: Play
) -> None:
    lesson = client.post("/api/sessions", json=STUDY, headers=at(DAY0)).json()
    assert all(exercise["type"] == "card" for exercise in lesson["exercises"])
    play(STUDY, DAY0, spell=False)
    session = start_spelling(client).json()
    assert session["kind"] == "spelling"
    assert [e["type"] for e in session["exercises"]] == ["spelling"] * 5
    # The lesson met house … cheap: spelling asks the ones just learned first (ADR 0064).
    assert [word_at(session, i) for i in range(5)] == ["cheap", "buy", "friend", "water", "house"]
    first = session["exercises"][0]
    # The word comes only to be heard (ADR 0047); everything else is the meaning, no word.
    assert first.pop("pronunciation") == {"key": "cheap", "text": "cheap"}
    assert set(first) == {"id", "type", "prompt", "slots", "separators", "tiles", "hint"}
    assert first["hint"] is None
    assert (first["prompt"]["translation"], first["slots"]) == ("дешёвый", 5)
    assert "cheap" not in str(first)
    assert all(letter in first["tiles"] for letter in "cheap")


def test_nothing_to_spell_before_any_word_is_met(client: TestClient) -> None:
    refused = start_spelling(client)
    assert (refused.status_code, refused.json()["error"]["code"]) == (409, "nothing_to_spell")


def test_the_first_try_counts_and_the_word_is_shown_once_answered(
    client: TestClient, db: Session, play: Play
) -> None:
    play(STUDY, DAY0, spell=False)
    session = start_spelling(client).json()
    first, word = session["exercises"][0]["id"], word_at(session, 0)
    missed = answer(client, session, first, typo(word)).json()
    assert (missed["correct"], missed["answer"], missed["inserted"]) == (False, word, [])
    again = answer(client, session, first, word).json()
    assert again == missed  # one stored answer per card: the first try
    for exercise in session["exercises"][1:]:
        answer(client, session, exercise["id"], headword_of(session["id"], exercise["id"]))
    summary = client.post(f"/api/sessions/{session['id']}/complete", headers=at(DAY0)).json()
    assert summary["spelling"] == {"words": 5, "first_try": 4, "needs_practice": 1}
    points = db.scalar(
        select(func.coalesce(func.sum(ReviewAttempt.points), 0)).where(
            ReviewAttempt.exercise_type == "spelling"
        )
    )
    assert points == 0  # spelling never earns points or a place on the board


def test_a_card_takes_a_rating_and_spelling_takes_letters(client: TestClient, play: Play) -> None:
    lesson = client.post("/api/sessions", json=STUDY, headers=at(DAY0)).json()
    wrong = client.post(
        f"/api/sessions/{lesson['id']}/attempts",
        json={"exercise_id": cards(lesson)[0]["id"], "response": spell("house")},
        headers=at(DAY0),
    )
    assert (wrong.status_code, wrong.json()["error"]["code"]) == (422, "wrong_response")


def spelling_state(client: TestClient, moment: datetime = DAY0) -> dict[str, Any]:
    stats = client.get("/api/decks/a1-a2/stats", headers=at(moment)).json()
    state: dict[str, Any] = stats["spelling_today"]
    return state


def spelled_words(client: TestClient, body: Mapping[str, object], moment: datetime) -> list[str]:
    """Starts a spelling session and names its words (read from the stored plan)."""
    session = client.post("/api/sessions", json=body, headers=at(moment)).json()
    return [headword_of(session["id"], exercise["id"]) for exercise in session["exercises"]]


def test_spelling_is_tracked_and_offered_after_a_lesson(client: TestClient, play: Play) -> None:
    client.patch("/api/me", json={"daily_target_words": 5})
    play(STUDY, DAY0, spell=False)
    report = progress(client)
    # The finished lesson keeps the day (ADR 0027); spelling waits for the learner.
    assert report["today"]["studied"] is True
    assert spelling_state(client) | {"met": 5} == {
        "ready": 5,
        "due": 0,
        "today": 5,
        "today_left": 5,
        "hard": 0,
        "known": 0,
        "met": 5,
        "words": 100,
        "paused": None,
    }
    spell_today(client, at(DAY0), "a1-a2", {"water": "wtaer"})
    # Spelled: nothing more for the main button today; the miss is a hard word.
    assert spelling_state(client) | {"met": 5} == {
        "ready": 0,
        "due": 0,
        "today": 5,
        "today_left": 0,
        "hard": 1,
        "known": 0,
        "met": 5,
        "words": 100,
        "paused": None,
    }
    nothing = client.post("/api/sessions", json=SPELLING, headers=at(DAY0))
    assert (nothing.status_code, nothing.json()["error"]["code"]) == (409, "nothing_to_spell")


def test_todays_words_can_be_spelled_again_and_extra_practice_changes_nothing(
    client: TestClient, play: Play
) -> None:
    play(STUDY, DAY0)  # the lesson and its spelling
    before = progress(client)
    today = {**SPELLING, "mode": "today"}
    again = spell_today(client, at(DAY0 + timedelta(minutes=5)), "a1-a2", start=today)
    assert again is not None and again["spelling"]["words"] == 5
    after = progress(client)
    # The heatmap counts the extra cards as the day's work.
    assert after["today"]["cards"] == before["today"]["cards"] + 5
    # Right again the same day, before it is due: no word climbs twice in a day.
    state = spelling_state(client)
    assert (state["known"], state["hard"]) == (0, 0)


def test_a_big_day_is_spelled_ten_words_at_a_time(client: TestClient, play: Play) -> None:
    client.patch("/api/me", json={"daily_target_words": 5})
    for hour in range(3):  # fifteen new words: five planned, ten as bonus
        play(STUDY, DAY0 + timedelta(hours=hour), spell=False)
    later = DAY0 + timedelta(hours=4)
    assert spelling_state(client, later)["ready"] == 10
    first = spelled_words(client, SPELLING, later)
    assert len(first) == 10  # in the order learned
    finish_active(client, later)
    assert spelling_state(client, later)["ready"] == 5
    # The size can be chosen: 5, 10, 20 or 30.
    rest = spell_today(client, at(later), "a1-a2", start={**SPELLING, "size": 20})
    assert rest is not None and rest["spelling"]["words"] == 5
    refused = client.post("/api/sessions", json={**SPELLING, "size": 7}, headers=at(later))
    assert refused.status_code == 422


def finish_active(client: TestClient, moment: datetime) -> None:
    """Spells the open session's words right and completes it."""
    active = client.post("/api/sessions", json=SPELLING, headers=at(moment)).json()  # resumes
    finish(client, active, at(moment))
    client.post(f"/api/sessions/{active['id']}/complete", headers=at(moment))


def test_a_misspelled_word_comes_back_until_it_is_spelled_on_three_days(
    client: TestClient, play: Play
) -> None:
    """ADR 0026: a miss is due the next day; right when due, it climbs and waits 3, then 7
    days; right on the third rung it is «умеет писать» and leaves the rotation."""
    play(STUDY, DAY0, spellings={"water": "wtaer"})
    assert spelling_state(client)["hard"] == 1
    # «Трудные» holds it at once; right again the same day, it is still hard (not due yet).
    assert spelled_words(client, {**SPELLING, "mode": "hard"}, DAY0) == ["water"]
    finish_active(client, DAY0)
    assert spelling_state(client)["hard"] == 1
    # The next morning it is due: the main set is water alone (the rest wait, none is new).
    day1 = DAY0 + timedelta(days=1)
    assert spelling_state(client, day1)["due"] == 1
    assert spelled_words(client, SPELLING, day1) == ["water"]
    finish_active(client, day1)  # right: rung 1
    hard = client.post("/api/sessions", json={**SPELLING, "mode": "hard"}, headers=at(day1))
    assert hard.status_code == 409  # no hard words left
    # The other four (spelled right on day 0, rung 1) are due on day 3; water on day 4.
    day3, day4 = DAY0 + timedelta(days=3), DAY0 + timedelta(days=4)
    assert spelling_state(client, day3)["due"] == 4
    spell_today(client, at(day3), "a1-a2")
    assert spelling_state(client, day3)["due"] == 0
    assert spelling_state(client, day4)["due"] == 1
    spell_today(client, at(day4), "a1-a2")  # water: rung 2, due a week later
    day10 = DAY0 + timedelta(days=10)
    spell_today(client, at(day10), "a1-a2")  # the four: rung 3
    assert spelling_state(client, day10)["known"] == 4
    day11 = DAY0 + timedelta(days=11)
    spell_today(client, at(day11), "a1-a2")  # water too
    state = spelling_state(client, day11)
    assert (state["known"], state["hard"], state["ready"]) == (5, 0, 0)


def test_a_hinted_word_counts_as_hard(client: TestClient, play: Play) -> None:
    play(STUDY, DAY0, spell=False)
    session = start_spelling(client).json()
    first = session["exercises"][0]["id"]
    hint(client, session, first, 0)
    answer(client, session, first, word_at(session, 0))
    assert spelling_state(client)["hard"] == 1


def test_a_word_heard_first_counts_as_hard_but_is_still_right(
    client: TestClient, play: Play
) -> None:
    """The sound is a hint (ADR 0047): only spelling from memory moves a word up."""
    play(STUDY, DAY0, spell=False)
    session = start_spelling(client).json()
    first, second = session["exercises"][0]["id"], session["exercises"][1]["id"]
    heard = client.post(
        f"/api/sessions/{session['id']}/attempts",
        json={
            "exercise_id": first,
            "response": {"kind": "spelling", "answer": word_at(session, 0), "heard": True},
        },
        headers=at(DAY0),
    ).json()
    # The learner is told it was right; only the ladder takes it as not from memory.
    assert heard["correct"] is True
    assert spelling_state(client)["hard"] == 1
    # A word spelled without listening isn't touched by that.
    assert answer(client, session, second, word_at(session, 1)).json()["correct"] is True
    assert spelling_state(client)["hard"] == 1


def test_random_draws_from_every_word_met(client: TestClient, play: Play) -> None:
    play(STUDY, DAY0)
    play(STUDY, DAY0 + timedelta(days=1), spell=False)
    later = DAY0 + timedelta(days=1, hours=1)
    words = spelled_words(client, {**SPELLING, "mode": "random", "size": 5}, later)
    assert len(words) == len(set(words)) == 5
    finish_active(client, later)
    everything = spelled_words(client, {**SPELLING, "mode": "random", "size": 30}, later)
    assert sorted(everything) == sorted(set(everything)) and len(everything) == 10  # each once


def hint(client: TestClient, session: dict[str, Any], exercise_id: str, position: int) -> Any:
    return client.post(
        f"/api/sessions/{session['id']}/exercises/{exercise_id}/hint",
        json={"position": position},
        headers=at(DAY0),
    )


def test_one_hint_per_card_gives_one_letter_and_never_more(client: TestClient, play: Play) -> None:
    play(STUDY, DAY0, spell=False)
    session = start_spelling(client).json()
    first, word = session["exercises"][0]["id"], word_at(session, 0)
    # Two letters built: the hint is the word's third letter.
    third = {"position": 2, "letter": word[2]}
    assert hint(client, session, first, 2).json() == third
    assert hint(client, session, first, 2).json() == third  # same slot
    second = hint(client, session, first, 3)
    assert (second.status_code, second.json()["error"]["code"]) == (409, "hint_used")
    # The card remembers its hint after a reload, and still hides the rest of the word.
    resumed = start_spelling(client).json()  # resumes the open one
    card = resumed["exercises"][0]
    assert card["hint"] == third
    card.pop("pronunciation")
    assert word not in str(card)
    # Another card has its own hint; past the end of a word there is no letter.
    other = session["exercises"][1]["id"]
    beyond = hint(client, session, other, len(word_at(session, 1)))
    assert (beyond.status_code, beyond.json()["error"]["code"]) == (422, "no_such_letter")


def test_no_hint_once_a_card_is_answered_or_for_flashcards(client: TestClient, play: Play) -> None:
    lesson = client.post("/api/sessions", json=STUDY, headers=at(DAY0)).json()
    flashcard = hint(client, lesson, cards(lesson)[0]["id"], 0)
    assert (flashcard.status_code, flashcard.json()["error"]["code"]) == (404, "exercise_not_found")
    play(STUDY, DAY0, spell=False)  # finishes the open lesson
    session = start_spelling(client).json()
    first = session["exercises"][0]["id"]
    answer(client, session, first, word_at(session, 0))
    late = hint(client, session, first, 0)
    assert (late.status_code, late.json()["error"]["code"]) == (409, "already_answered")


def test_a_paused_spelling_keeps_its_place_and_never_blocks_a_lesson(
    client: TestClient, play: Play
) -> None:
    """ADR 0026: left unfinished, spelling says how far it got and resumes there; a lesson can
    be taken meanwhile."""
    play(STUDY, DAY0, spell=False)
    session = start_spelling(client).json()
    first, second = session["exercises"][0]["id"], session["exercises"][1]["id"]
    answer(client, session, first, word_at(session, 0))
    answer(client, session, second, typo(word_at(session, 1)))
    assert spelling_state(client)["paused"] == {"spelled": 2, "right": 1, "total": 5}

    # A lesson starts as usual, beside the paused spelling.
    later = DAY0 + timedelta(days=1)
    lesson = client.post("/api/sessions", json=STUDY, headers=at(later)).json()
    assert lesson["kind"] == "study" and lesson["id"] != session["id"]
    assert (
        client.get("/api/sessions/active", headers=at(later)).json()["session"]["id"]
        == (lesson["id"])
    )
    # The main button resumes the paused one, with its two answers.
    resumed = client.post("/api/sessions", json=SPELLING, headers=at(later)).json()
    assert resumed["id"] == session["id"] and len(resumed["results"]) == 2
    finish(client, resumed, at(later))
    client.post(f"/api/sessions/{session['id']}/complete", headers=at(later))
    assert spelling_state(client, later)["paused"] is None


def test_choosing_another_set_replaces_a_paused_spelling_and_keeps_its_answers(
    client: TestClient, play: Play
) -> None:
    """ADR 0050: the learner stops one spelling to practise another set; what they spelled counts,
    and the main button then resumes the new one."""
    play(STUDY, DAY0, spell=False)
    paused = start_spelling(client).json()
    answer(client, paused, paused["exercises"][0]["id"], word_at(paused, 0))
    answer(client, paused, paused["exercises"][1]["id"], typo(word_at(paused, 1)))

    hard = client.post("/api/sessions", json={**SPELLING, "mode": "hard"}, headers=at(DAY0)).json()
    assert hard["id"] != paused["id"] and hard["results"] == []
    assert spelling_state(client)["paused"] == {"spelled": 0, "right": 0, "total": 1}
    assert spelling_state(client)["hard"] == 1  # «wtaer» still counts

    assert start_spelling(client).json()["id"] == hard["id"]


def test_a_set_with_no_words_leaves_a_paused_spelling_alone(client: TestClient, play: Play) -> None:
    play(STUDY, DAY0, spell=False)
    paused = start_spelling(client).json()
    answer(client, paused, paused["exercises"][0]["id"], word_at(paused, 0))

    empty = client.post("/api/sessions", json={**SPELLING, "mode": "hard"}, headers=at(DAY0))
    assert (empty.status_code, empty.json()["error"]["code"]) == (409, "nothing_to_spell")
    assert spelling_state(client)["paused"] == {"spelled": 1, "right": 1, "total": 5}
    assert start_spelling(client).json()["id"] == paused["id"]


def own_deck(client: TestClient, headwords: list[str]) -> str:
    """A deck of the learner's own with these words, all met today in one lesson."""
    deck: str = client.post("/api/decks", json={"title": "Свои"}, headers=at(DAY0)).json()["id"]
    for headword in headwords:
        client.post(
            f"/api/decks/{deck}/words",
            json={
                "headword": headword,
                "pos": "noun",
                "translation": f"перевод {headword[::-1]}",
                "example": f"An example with {headword}.",
            },
            headers=at(DAY0),
        )
    return deck


def test_each_deck_spells_only_its_own_words(client: TestClient, play: Play) -> None:
    """ADR 0056: words met today in another deck never reach this deck's spelling."""
    client.patch("/api/me", json={"daily_target_words": 5})
    play(STUDY, DAY0, spell=False)  # five course words
    mine = own_deck(client, ["kettle", "ladder"])
    play({"kind": "study", "deck_id": mine}, DAY0, spell=False)

    course = {"kind": "spelling", "deck_id": "a1-a2", "size": 30}
    for mode in ("mix", "today", "random"):
        words = spelled_words(client, {**course, "mode": mode}, DAY0)
        assert len(words) == 5 and not {"kettle", "ladder"} & set(words), mode
    for mode in ("mix", "today", "random"):
        own = {"kind": "spelling", "deck_id": mine, "mode": mode, "size": 30}
        assert sorted(spelled_words(client, own, DAY0)) == ["kettle", "ladder"], mode

    stats = client.get(f"/api/decks/{mine}/stats", headers=at(DAY0)).json()["spelling_today"]
    assert (stats["met"], stats["today"]) == (2, 2)
    assert spelling_state(client)["met"] == 5

    # A miss in one deck is hard there only.
    spell_today(client, at(DAY0), mine, {"kettle": "ketle"}, start={"mode": "today"})
    assert spelling_state(client)["hard"] == 0
    hard = {"kind": "spelling", "deck_id": mine, "mode": "hard"}
    assert spelled_words(client, hard, DAY0) == ["kettle"]


def test_a_spelling_paused_in_one_deck_is_not_another_decks(client: TestClient, play: Play) -> None:
    """ADR 0056: the other deck neither shows it nor resumes it; starting there sets it aside,
    as a lesson in another deck is (ADR 0035), and its answers stay."""
    play(STUDY, DAY0, spell=False)
    mine = own_deck(client, ["kettle", "ladder"])
    play({"kind": "study", "deck_id": mine}, DAY0, spell=False)
    paused = start_spelling(client).json()
    answer(client, paused, paused["exercises"][0]["id"], word_at(paused, 0))

    stats = client.get(f"/api/decks/{mine}/stats", headers=at(DAY0)).json()["spelling_today"]
    assert stats["paused"] is None
    own = client.post(
        "/api/sessions", json={"kind": "spelling", "deck_id": mine}, headers=at(DAY0)
    ).json()
    assert own["id"] != paused["id"] and own["deck_id"] == mine
    assert sorted(headword_of(own["id"], e["id"]) for e in own["exercises"]) == ["kettle", "ladder"]
    assert spelling_state(client)["paused"] is None  # set aside, not resumed


def test_all_words_spells_the_whole_deck_and_unseen_words_stay_off_the_ladder(
    client: TestClient, play: Play
) -> None:
    """ADR 0064: «Все слова» takes every word of the deck in its order, met or not. A word no
    lesson has shown is practice there: missed, it doesn't become hard, so the main button never
    offers it."""
    play(STUDY, DAY0, spell=False)  # house, water, friend, buy, cheap
    everything = {**SPELLING, "mode": "all", "size": 10}
    session = client.post("/api/sessions", json=everything, headers=at(DAY0)).json()
    # All hundred, whatever `size` says (ADR 0108): cut to ten, the rest were never reached.
    words = [word_at(session, i) for i in range(len(session["exercises"]))]
    assert len(words) == len(set(words)) == 100
    assert words[:6] == ["house", "water", "friend", "buy", "cheap", "money"]  # money: never met
    assert spelling_state(client)["words"] == 100
    for index, exercise in enumerate(session["exercises"]):
        assert (
            answer(client, session, exercise["id"], typo(words[index])).json()["correct"] is False
        )
    client.post(f"/api/sessions/{session['id']}/complete", headers=at(DAY0))
    assert spelling_state(client)["hard"] == 5  # the five met words only
    # The next morning the main button gives the five due words, none of the unseen ones.
    day1 = DAY0 + timedelta(days=1)
    assert sorted(spelled_words(client, SPELLING, day1)) == sorted(words[:5])


def test_new_words_met_since_a_spelling_was_left_start_a_fresh_one(
    client: TestClient, play: Play
) -> None:
    """ADR 0064: the main button resumes a spelling left unfinished, unless new words were met in
    the deck since; then it starts afresh with the words just learned first."""
    play(STUDY, DAY0, spell=False)  # house … cheap
    paused = start_spelling(client).json()
    answer(client, paused, paused["exercises"][0]["id"], word_at(paused, 0))
    later = DAY0 + timedelta(hours=1)
    play(STUDY, later, spell=False)  # five more: money … morning
    # The deck's page no longer offers to continue it; what was spelled stays.
    assert spelling_state(client, later)["paused"] is None
    fresh = client.post("/api/sessions", json=SPELLING, headers=at(later)).json()
    assert fresh["id"] != paused["id"]
    assert [word_at(fresh, i) for i in range(5)] == ["morning", "busy", "wait", "city", "money"]
