"""Drafting a deck from a teacher's text (ADR 0018): the draft lands in the deck for review,
course words are linked, doubtful cards are flagged and unusable ones reported, never dropped."""

from datetime import UTC, datetime
from types import SimpleNamespace
from typing import Any

import httpx2
import openai
import pytest
from fastapi.testclient import TestClient

from app.api.decks import get_provider
from app.core.config import Settings
from app.core.errors import ApiError
from app.main import create_app
from app.services.generation import (
    DeepSeekProvider,
    DemoProvider,
    DraftCard,
    Level,
    Pos,
    flags,
    provider_for,
    word_key,
)
from tests.support import at

MOMENT = datetime(2026, 11, 5, 9, 0, tzinfo=UTC)
TEXT = (
    "After several setbacks, the company managed to carry out the experiment. "
    "Scientists measured the pollution in the river every morning."
)


def as_(name: str) -> dict[str, str]:
    return {"X-Dev-User": name} | at(MOMENT)


def draft_deck(client: TestClient) -> dict[str, Any]:
    deck: dict[str, Any] = client.post(
        "/api/decks", json={"title": "Unit 4"}, headers=as_("olga")
    ).json()
    return deck


class FixedProvider:
    """Answers as a model might, mistakes included."""

    name = "deepseek"

    def __init__(self) -> None:
        self.asked: dict[str, Any] = {}

    def draft(
        self, text: str, count: int, level: Level, avoid: list[str], language: str
    ) -> list[DraftCard]:
        self.asked = {"count": count, "level": level, "avoid": avoid}

        def card(headword: str, translation: str, example: str, pos: Pos = "noun") -> DraftCard:
            return DraftCard(
                headword=headword,
                pos=pos,
                translation=translation,
                example=example,
                example_translation="",
                source_sentence=TEXT.split(". ")[0] + ".",
            )

        return [
            card("setback", "неудача", "The rain was a setback."),
            card(" Carry  Out ", "проводить", "They carried out the test.", "phrase"),
            card("money", "деньги", "No money."),  # a course word: linked
            card("setback", "неудача", "Again."),  # a duplicate
            card("not valid!", "нет", "Nope."),
            card("pollution", "pollution", "Air pollution is bad."),  # not Russian: flagged
        ]


class FailingProvider(DemoProvider):
    """The drafting service down."""

    def draft(
        self, text: str, count: int, level: Level, avoid: list[str], language: str
    ) -> list[DraftCard]:
        raise ApiError(502, "generation_failed", "The drafting service did not answer")


@pytest.fixture
def fixed(client: TestClient) -> FixedProvider:
    provider = FixedProvider()
    app = client.app
    assert hasattr(app, "dependency_overrides")
    app.dependency_overrides[get_provider] = lambda: provider
    return provider


def test_demo_drafts_cards_from_the_text_itself(client: TestClient) -> None:
    deck = draft_deck(client)
    result = client.post(
        f"/api/decks/{deck['id']}/generate", json={"text": TEXT, "count": 5}, headers=as_("olga")
    ).json()
    assert result["provider"] == "demo" and result["added"] == 5
    words = result["deck"]["words"]
    # Long lowercase words of the text, in order: a stand-in for a model's choice.
    assert [w["word"]["headword"] for w in words] == [
        "several", "setbacks", "company", "managed", "experiment",
    ]  # fmt: skip
    assert words[0]["source_sentence"].startswith("After several setbacks")
    assert result["deck"]["status"] == "draft"  # reviewed before it is given


def test_a_draft_is_checked_and_problems_are_reported(
    client: TestClient, fixed: FixedProvider
) -> None:
    deck = draft_deck(client)
    result = client.post(
        f"/api/decks/{deck['id']}/generate",
        json={"text": TEXT, "count": 10, "level": "A2"},
        headers=as_("olga"),
    ).json()
    assert fixed.asked == {"count": 10, "level": "A2", "avoid": []}
    words = {w["word"]["headword"]: w for w in result["deck"]["words"]}
    assert list(words) == ["setback", "carry out", "money", "pollution"]
    assert words["money"]["from_course"] and words["money"]["word"]["id"] == "money"
    assert words["carry out"]["flags"] == []  # "carried out" uses the phrase
    assert words["pollution"]["flags"] == ["translation_wrong_language"]
    assert {(s["headword"], s["reason"]) for s in result["skipped"]} == {
        ("setback", "duplicate"),
        ("not valid!", "invalid"),
    }
    # A second draft knows what the deck already holds.
    client.post(f"/api/decks/{deck['id']}/generate", json={"text": TEXT}, headers=as_("olga"))
    assert set(fixed.asked["avoid"]) == {"setback", "carry out", "money", "pollution"}


def test_only_the_author_drafts_and_the_text_has_limits(client: TestClient) -> None:
    deck = draft_deck(client)
    url = f"/api/decks/{deck['id']}/generate"
    assert client.post(url, json={"text": TEXT}, headers=as_("pavel")).status_code == 404
    assert client.post(url, json={"text": "too short"}, headers=as_("olga")).status_code == 422
    # Any number of words from 1 to 50 (ADR 0029); photos up to 4 at a time.
    for count, status in ((0, 422), (51, 422), ("ten", 422)):
        body = {"text": TEXT, "count": count}
        assert client.post(url, json=body, headers=as_("olga")).status_code == status
    body = {"text": TEXT, "count": 5, "photos": 5}
    assert client.post(url, json=body, headers=as_("olga")).status_code == 422
    too_long = {"text": "word " * 4001}
    assert client.post(url, json=too_long, headers=as_("olga")).status_code == 422


def test_up_to_fifty_words_are_asked_for(client: TestClient, fixed: FixedProvider) -> None:
    deck = draft_deck(client)
    url = f"/api/decks/{deck['id']}/generate"
    for count in (1, 50):
        response = client.post(url, json={"text": TEXT, "count": count}, headers=as_("olga"))
        assert response.status_code == 200 and fixed.asked["count"] == count


def test_a_deck_takes_eight_photos_in_all_and_a_failed_draft_spends_none(
    client: TestClient,
) -> None:
    deck = draft_deck(client)
    url = f"/api/decks/{deck['id']}/generate"
    editor = client.get(f"/api/decks/{deck['id']}/edit", headers=as_("olga")).json()
    assert editor["photos_left"] == 8
    first = client.post(url, json={"text": TEXT, "count": 1, "photos": 4}, headers=as_("olga"))
    assert first.json()["deck"]["photos_left"] == 4
    # A draft the service fails spends nothing.
    app = client.app
    assert hasattr(app, "dependency_overrides")
    app.dependency_overrides[get_provider] = lambda: FailingProvider()
    failed = client.post(url, json={"text": TEXT, "count": 1, "photos": 4}, headers=as_("olga"))
    assert failed.status_code == 502
    del app.dependency_overrides[get_provider]
    second = client.post(url, json={"text": TEXT, "count": 1, "photos": 4}, headers=as_("olga"))
    assert second.json()["deck"]["photos_left"] == 0
    ninth = client.post(url, json={"text": TEXT, "count": 1, "photos": 1}, headers=as_("olga"))
    assert (ninth.status_code, ninth.json()["error"]["code"]) == (409, "photo_limit")
    # Typed or pasted text still drafts.
    assert client.post(url, json={"text": TEXT, "count": 1}, headers=as_("olga")).status_code == 200


def test_drafts_are_limited_per_day(client: TestClient) -> None:
    deck = draft_deck(client)
    url = f"/api/decks/{deck['id']}/generate"
    responses = [
        client.post(url, json={"text": TEXT, "count": 5}, headers=as_("olga")) for _ in range(21)
    ]
    assert [r.status_code for r in responses[-2:]] == [200, 429]
    assert responses[-1].json()["error"]["code"] == "generation_limit"


PRODUCTION: dict[str, Any] = {
    "environment": "production",
    "auth_mode": "jwt",
    "auth_issuer": "https://x.supabase.co/auth/v1",
    "supabase_secret_key": "k",
}


def settings(**values: Any) -> Settings:
    # Explicit values win over the environment and .env, so a developer's own key changes nothing.
    values = {"deepseek_api_key": None, "generation_provider": "auto"} | values
    return Settings(database_url="postgresql+psycopg://localhost/x", **values)


def test_which_provider_drafts() -> None:
    assert isinstance(provider_for(settings()), DemoProvider)
    assert provider_for(settings(deepseek_api_key="k")).name == "deepseek"
    assert isinstance(
        provider_for(settings(generation_provider="demo", deepseek_api_key="k")), DemoProvider
    )
    production = PRODUCTION
    with pytest.raises(ApiError) as missing:
        provider_for(settings(**production))
    assert missing.value.status == 503


def test_flags_point_at_what_to_check() -> None:
    assert flags("carry out", "проводить", "They carried out the test.", "ru") == []
    assert flags("manage to", "суметь", "She managed to finish.", "ru") == []
    assert flags("setback", "setback", "No word here.", "ru") == [
        "translation_wrong_language",
        "example_without_word",
    ]
    assert "example_long" in flags("x", "икс", "x " * 90, "ru")


def test_the_app_starts_without_a_key() -> None:
    assert create_app() is not None


# --- DeepSeek, with its client stood in for (no key here, no network in tests) -----------------

CARD_JSON = (
    '{"cards": [{"headword": "carry out", "pos": "phrase", "translation": "проводить",'
    ' "example": "They carried out the test.", "example_translation": "Они провели тест.",'
    ' "source_sentence": "The company managed to carry out the experiment."}]}'
)


class Completions:
    """Plays back answers in order; an exception is raised instead of answered."""

    def __init__(self, *answers: Any) -> None:
        self.answers = list(answers)
        self.requests: list[dict[str, Any]] = []

    def create(self, **request: Any) -> Any:
        self.requests.append(request)
        answer = self.answers.pop(0)
        if isinstance(answer, Exception):
            raise answer
        content, finish = answer if isinstance(answer, tuple) else (answer, "stop")
        message = SimpleNamespace(content=content)
        usage = SimpleNamespace(completion_tokens=16000)
        choices = [SimpleNamespace(message=message, finish_reason=finish)]
        return SimpleNamespace(choices=choices, usage=usage)


def deepseek(completions: Completions) -> DeepSeekProvider:
    provider = DeepSeekProvider("k", "deepseek-flash")
    provider._client = SimpleNamespace(chat=SimpleNamespace(completions=completions))  # type: ignore[assignment]
    return provider


def status_error(status: int) -> openai.APIStatusError:
    response = httpx2.Response(status, request=httpx2.Request("POST", "https://api.deepseek.com"))
    cls = {401: openai.AuthenticationError, 429: openai.RateLimitError}.get(
        status, openai.APIStatusError
    )
    return cls("error", response=response, body=None)


def test_deepseek_asks_for_json_and_reads_the_cards() -> None:
    completions = Completions(CARD_JSON)
    cards = deepseek(completions).draft(TEXT, 10, "B1", ["setback"], "ru")
    assert [card.headword for card in cards] == ["carry out"]
    request = completions.requests[0]
    assert request["model"] == "deepseek-flash"
    assert request["response_format"] == {"type": "json_object"}
    # Reasoning off: with it, a 20-word draft ran past the token limit (the first live failure).
    assert request["extra_body"] == {"thinking": {"type": "disabled"}}
    assert "json" in request["messages"][0]["content"]  # JSON mode needs the word and an example
    assert "Already in the deck: setback." in request["messages"][1]["content"]


def test_deepseek_tries_once_more_after_an_empty_answer() -> None:
    assert len(deepseek(Completions("", CARD_JSON)).draft(TEXT, 10, "B1", [], "ru")) == 1
    with pytest.raises(ApiError) as empty:
        deepseek(Completions("", "  ")).draft(TEXT, 10, "B1", [], "ru")
    assert empty.value.code == "generation_failed"


@pytest.mark.parametrize(
    ("answer", "code"),
    [
        ('{"words": []}', "generation_failed"),  # not the asked shape
        ((CARD_JSON[:40], "length"), "generation_too_long"),  # cut off
        (status_error(401), "generation_unavailable"),
        (status_error(402), "generation_no_credits"),
        (status_error(429), "generation_busy"),
        (status_error(500), "generation_failed"),
    ],
)
def test_deepseek_failures_say_what_happened(answer: Any, code: str) -> None:
    with pytest.raises(ApiError) as failed:
        deepseek(Completions(answer)).draft(TEXT, 10, "B1", [], "ru")
    assert failed.value.code == code


def test_an_unexpected_part_of_speech_is_other_not_a_failed_draft() -> None:
    answer = CARD_JSON.replace('"pos": "phrase"', '"pos": "preposition"')
    (card,) = deepseek(Completions(answer)).draft(TEXT, 10, "B1", [], "ru")
    assert card.pos == "other"


def test_a_dev_header_asks_for_the_demo_whatever_the_server_holds() -> None:
    keyed = settings(generation_provider="deepseek", deepseek_api_key="k")
    asked = SimpleNamespace(headers={"X-Dev-Generation": "demo"})
    assert isinstance(get_provider(asked, keyed), DemoProvider)  # type: ignore[arg-type]
    plain = SimpleNamespace(headers={})
    assert get_provider(plain, keyed).name == "deepseek"  # type: ignore[arg-type]
    production = settings(generation_provider="deepseek", deepseek_api_key="k", **PRODUCTION)
    assert get_provider(asked, production).name == "deepseek"  # type: ignore[arg-type]


def test_deepseek_fills_cards_for_the_words_named() -> None:
    completions = Completions(CARD_JSON)
    cards = deepseek(completions).fill(["carry out", "reluctant"], "A2", "ru")
    assert [card.headword for card in cards] == ["carry out"]
    system, user = (message["content"] for message in completions.requests[0]["messages"])
    assert "The learner names the words" in system and "json" in system
    assert "Learners' level: A2." in user and "- carry out\n- reluctant" in user
    assert completions.requests[0]["extra_body"] == {"thinking": {"type": "disabled"}}


def test_deepseek_chooses_words_for_a_topic() -> None:
    completions = Completions(CARD_JSON)
    cards = deepseek(completions).topic("в аэропорту", 10, "A2", ["passport"], "ru")
    assert [card.headword for card in cards] == ["carry out"]
    system, user = (message["content"] for message in completions.requests[0]["messages"])
    assert "names a topic" in system and "json" in system
    assert "Learners' level: A2. Choose 10 words or phrases." in user
    assert "Already in the deck: passport." in user and "<topic>\nв аэропорту\n</topic>" in user


def test_a_word_has_one_key_however_it_is_written() -> None:
    same = [
        ("Floods", "flood"),
        ("check-in", "Check in"),
        ("glaciers", "glacier"),
        ("policies", "policy"),
        ("boxes", "box"),
        ("greenhouse gases", "greenhouse gas"),
    ]
    for one, other in same:
        assert word_key(one) == word_key(other), (one, other)
    for word in ("glass", "bus", "crisis", "status", "flooding"):
        assert word_key(word) == word, word


def test_a_key_in_dotenv_never_reaches_the_tests() -> None:
    # The mentor calls DeepSeek whenever there is a key; a developer's own key in .env would make
    # the suite talk to the real model and fail on its replies (tests/conftest.py blanks it).
    assert not Settings().deepseek_api_key
