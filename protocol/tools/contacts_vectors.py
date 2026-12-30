#!/usr/bin/env python3
"""Writes protocol/test-vectors/contacts-sync-v1.json: contacts and call history kept on a computer.

request: contacts.sync, contacts.photos and calllog.sync as the phone decodes them (each vector names its kind).
status, contactsPage, photos, callsPage: contacts.status and calllog.status, contacts.page, contacts.photos_result and
calllog.page as a computer decodes them; 'android': true means the phone also writes exactly that plaintext.
ranges: call ids to the 'present' ranges the phone writes. numberKey: when two written numbers are the same person
(equal keys), and what is not a number at all (null). search: the contacts a computer finds for a query, in order.
Expected values are normalised: requestId lowercased, absent optionals null, lengths in UTF-16 units.
Names and numbers are made up. Edit here, then run it.
"""
import base64
import json
import pathlib

OUT = pathlib.Path(__file__).resolve().parents[1] / "test-vectors" / "contacts-sync-v1.json"
R = "5b6c7d8e-9f01-4a2b-8c3d-4e5f60718293"


def sized(prefix, total):
    """A JSON object string of exactly `total` bytes: prefix, padding, then the closing quote and brace."""
    body = prefix + "x" * (total - len(prefix.encode()) - 2) + '"}'
    assert len(body.encode()) == total
    return body


request, status, contacts, photos, calls = [], [], [], [], []


def q(name, kind, p, expect, raw=False):
    request.append({"name": name, "kind": kind, ("plaintextString" if raw else "plaintext"): p, "expect": expect})


def add(target, name, p, expect, raw=False, android=False):
    v = {"name": name, ("plaintextString" if raw else "plaintext"): p, "expect": expect}
    if android:
        v["android"] = True
    target.append(v)


# contacts.sync and calllog.sync
for kind in ("contacts.sync", "calllog.sync"):
    q(kind + ", from the start", kind, {"version": 1, "requestId": R, "limit": 200}, {"requestId": R, "since": None, "limit": 200})
    q(kind + ", from a cursor", kind, {"version": 1, "requestId": R.upper(), "since": "1.9.0.7.3.0", "limit": 50}, {"requestId": R, "since": "1.9.0.7.3.0", "limit": 50})
    q(kind + ", a null cursor is absent", kind, {"version": 1, "requestId": R, "since": None, "limit": 1}, {"requestId": R, "since": None, "limit": 1})
    q(kind + ", 128 characters", kind, {"version": 1, "requestId": R, "since": "1" * 128, "limit": 1}, {"requestId": R, "since": "1" * 128, "limit": 1})
    q(kind + ", 129 characters", kind, {"version": 1, "requestId": R, "since": "1" * 129, "limit": 1}, "reject")
    q(kind + ", an empty cursor", kind, {"version": 1, "requestId": R, "since": "", "limit": 1}, "reject")
    q(kind + ", a cursor that is not ASCII", kind, {"version": 1, "requestId": R, "since": "é", "limit": 1}, "reject")
    q(kind + ", a cursor that is a number", kind, {"version": 1, "requestId": R, "since": 5, "limit": 1}, "reject")
    q(kind + ", limit 0", kind, {"version": 1, "requestId": R, "limit": 0}, "reject")
    q(kind + ", limit 201", kind, {"version": 1, "requestId": R, "limit": 201}, "reject")
    q(kind + ", no limit", kind, {"version": 1, "requestId": R}, "reject")
    q(kind + ", no request ID", kind, {"version": 1, "limit": 1}, "reject")
    q(kind + ", version 2", kind, {"version": 2, "requestId": R, "limit": 1}, "reject")
    q(kind + ", duplicate key", kind, '{"version":1,"requestId":"%s","limit":1,"limit":2}' % R, "reject", raw=True)
    q(kind + ", over 1 KiB", kind, sized('{"version":1,"requestId":"%s","limit":1,"pad":"' % R, 1025), "reject", raw=True)
# contacts.photos
q("photos, two", "contacts.photos", {"version": 1, "requestId": R, "ids": [7, 9]}, {"requestId": R, "ids": [7, 9]})
q("photos, eight", "contacts.photos", {"version": 1, "requestId": R, "ids": list(range(1, 9))}, {"requestId": R, "ids": list(range(1, 9))})
q("photos, nine", "contacts.photos", {"version": 1, "requestId": R, "ids": list(range(1, 10))}, "reject")
q("photos, none", "contacts.photos", {"version": 1, "requestId": R, "ids": []}, "reject")
q("photos, the same twice", "contacts.photos", {"version": 1, "requestId": R, "ids": [7, 7]}, "reject")
q("photos, id 0", "contacts.photos", {"version": 1, "requestId": R, "ids": [0]}, "reject")
q("photos, id a string", "contacts.photos", {"version": 1, "requestId": R, "ids": ["7"]}, "reject")
q("photos, no ids", "contacts.photos", {"version": 1, "requestId": R}, "reject")

# contacts.status and calllog.status
for access in ("on", "off", "unavailable"):
    add(status, access, {"version": 1, "access": access}, {"access": access}, android=True)
add(status, "an unknown value reads as off", {"version": 1, "access": "later"}, {"access": "off"})
add(status, "a boolean", {"version": 1, "access": True}, "reject")
add(status, "no access", {"version": 1}, "reject")
add(status, "version 2", {"version": 2, "access": "on"}, "reject")
add(status, "over 256 bytes", sized('{"version":1,"access":"on","pad":"', 257), "reject", raw=True)

# contacts.page
anna = {"id": 7, "name": "Anna Kapoor", "starred": True, "numbers": [{"address": "+44 7700 900123", "label": "Mobile"}, {"address": "020 7946 0000", "label": "Work"}], "photo": "31.2"}
rohan = {"id": 9, "name": "Rohan", "numbers": [{"address": "100200"}]}
rohan_x = {"id": 9, "name": "Rohan", "starred": False, "numbers": [{"address": "100200", "label": None}], "photo": None}


def page(**kw):
    return {"version": 1, "requestId": R, "contacts": [], "removed": [], "cursor": "1.9.0.7.3.0", "more": False, "reset": False, **kw}


def page_x(**kw):
    return {"requestId": R, "contacts": [], "removed": [], "cursor": "1.9.0.7.3.0", "more": False, "reset": False, "error": None, **kw}


add(contacts, "two contacts, more to come", page(contacts=[anna, rohan], more=True), page_x(contacts=[anna, rohan_x], more=True), android=True)
add(contacts, "nothing new", page(), page_x(), android=True)
add(contacts, "two contacts gone", page(removed=[4, 11]), page_x(removed=[4, 11]), android=True)
add(contacts, "start again", page(reset=True, cursor="1.9.9.0.0.9"), page_x(reset=True, cursor="1.9.9.0.0.9"), android=True)
for error in ("disabled", "permission", "unavailable", "rate_limited"):
    add(contacts, error, {"version": 1, "requestId": R, "contacts": [], "removed": [], "more": False, "reset": False, "error": error},
        page_x(cursor=None, error=error), android=True)
add(contacts, "an unknown error reads as unavailable and empties the page", page(contacts=[anna], removed=[4], more=True, error="busy"), page_x(cursor=None, error="unavailable"))
add(contacts, "missing removed, more and reset", {"version": 1, "requestId": R, "contacts": [rohan], "cursor": "a"}, page_x(contacts=[rohan_x], cursor="a"))
add(contacts, "invalid contacts are dropped", page(contacts=[
    {"id": 0, "name": "Zero", "numbers": [{"address": "1"}]}, {"id": 2, "name": "", "numbers": [{"address": "1"}]}, {"id": 3, "name": "No number", "numbers": []},
    {"id": 4, "name": "x" * 129, "numbers": [{"address": "1"}]}, {"id": 5, "name": "Nine", "numbers": [{"address": str(n)} for n in range(1, 10)]},
    {"id": 6, "name": "Long number", "numbers": [{"address": "1" * 65}]}, {"id": 8, "name": "Label", "numbers": [{"address": "1", "label": "x" * 33}]},
    {"id": 10, "name": "Photo", "numbers": [{"address": "1"}], "photo": "x" * 33}, {"id": 12, "name": "Starred", "starred": 1, "numbers": [{"address": "1"}]},
    "text", rohan]), page_x(contacts=[rohan_x]))
add(contacts, "an empty label and photo are absent", page(contacts=[{"id": 9, "name": "Rohan", "numbers": [{"address": "100200", "label": ""}], "photo": ""}]), page_x(contacts=[rohan_x]))
add(contacts, "invalid removed ids are dropped", page(removed=[0, "4", 5, -1]), page_x(removed=[5]))
add(contacts, "201 contacts", page(contacts=[{"id": n, "name": "A", "numbers": [{"address": "1"}]} for n in range(1, 202)]), "reject")
add(contacts, "2,001 removed", page(removed=list(range(1, 2002))), "reject")
add(contacts, "no cursor", {"version": 1, "requestId": R, "contacts": [], "more": False}, "reject")
add(contacts, "contacts missing", {"version": 1, "requestId": R, "cursor": "a"}, "reject")
add(contacts, "no request ID", {"version": 1, "contacts": [], "cursor": "a"}, "reject")
add(contacts, "duplicate key", '{"version":1,"requestId":"%s","contacts":[],"cursor":"a","cursor":"b"}' % R, "reject", raw=True)
add(contacts, "over 40 KiB", sized('{"version":1,"requestId":"%s","contacts":[],"cursor":"a","pad":"' % R, 40961), "reject", raw=True)

# contacts.photos_result: a stand-in for the JPEG's bytes, which nobody decodes here
small, full, over = (base64.b64encode(b"\xff\xd8\xff" + b"\x00" * n).decode() for n in (5, 3069, 3070))
add(photos, "two photos", {"version": 1, "requestId": R, "photos": [{"id": 7, "photo": "31.2", "data": small}, {"id": 9, "photo": "40.1", "data": small}]},
    {"requestId": R, "photos": [{"id": 7, "photo": "31.2", "bytes": 8}, {"id": 9, "photo": "40.1", "bytes": 8}], "error": None}, android=True)
add(photos, "none left", {"version": 1, "requestId": R, "photos": []}, {"requestId": R, "photos": [], "error": None}, android=True)
add(photos, "rate limited", {"version": 1, "requestId": R, "photos": [], "error": "rate_limited"}, {"requestId": R, "photos": [], "error": "rate_limited"}, android=True)
add(photos, "3,072 bytes", {"version": 1, "requestId": R, "photos": [{"id": 7, "photo": "1", "data": full}]}, {"requestId": R, "photos": [{"id": 7, "photo": "1", "bytes": 3072}], "error": None})
add(photos, "invalid entries are dropped", {"version": 1, "requestId": R, "photos": [{"id": 7, "photo": "1", "data": over}, {"id": 8, "photo": "", "data": small}, {"id": 9, "photo": "1", "data": "!"},
    {"id": 0, "photo": "1", "data": small}, {"id": 11, "photo": "1", "data": ""}, {"id": 12, "photo": "1", "data": small}]},
    {"requestId": R, "photos": [{"id": 12, "photo": "1", "bytes": 8}], "error": None})
add(photos, "nine photos", {"version": 1, "requestId": R, "photos": [{"id": n, "photo": "1", "data": small} for n in range(1, 10)]}, "reject")
add(photos, "photos missing", {"version": 1, "requestId": R}, "reject")

# calllog.page
out_call = {"id": 501, "address": "+447700900123", "name": "Anna Kapoor", "type": "outgoing", "date": 1793091600000, "duration": 184, "sim": "EE"}
private = {"id": 500, "address": "", "type": "missed", "date": 1793091000000, "duration": 0}
private_x = {**private, "name": None, "sim": None}


def log(**kw):
    return {"version": 1, "requestId": R, "calls": [], "cursor": "1.8.501", "more": False, "reset": False, **kw}


def log_x(**kw):
    return {"requestId": R, "calls": [], "present": None, "cursor": "1.8.501", "more": False, "reset": False, "error": None, **kw}


add(calls, "two calls and what is left", log(calls=[out_call, private], present=[[480, 490], [500, 501]]), log_x(calls=[out_call, private_x], present=[[480, 490], [500, 501]]), android=True)
add(calls, "more to come", log(calls=[out_call], more=True), log_x(calls=[out_call], more=True), android=True)
add(calls, "history cleared on the phone", log(present=[]), log_x(present=[]), android=True)
add(calls, "start again", log(reset=True), log_x(reset=True), android=True)
add(calls, "permission", {"version": 1, "requestId": R, "calls": [], "more": False, "reset": False, "error": "permission"}, log_x(cursor=None, error="permission"), android=True)
add(calls, "present with more is ignored", log(calls=[out_call], more=True, present=[[1, 2]]), log_x(calls=[out_call], more=True))
add(calls, "an unknown type reads as incoming", log(calls=[{**private, "type": "video"}]), log_x(calls=[{**private_x, "type": "incoming"}]))
add(calls, "invalid calls are dropped", log(calls=[{**out_call, "id": 0}, {**out_call, "date": -1}, {**out_call, "duration": "4"}, {**out_call, "address": "1" * 65}, {**out_call, "sim": "x" * 65}, {**out_call, "name": 5}, private]),
    log_x(calls=[private_x]))
add(calls, "a range the wrong way round", log(present=[[9, 3]]), "reject")
add(calls, "ranges out of order", log(present=[[9, 12], [3, 4]]), "reject")
add(calls, "ranges that overlap", log(present=[[3, 9], [9, 12]]), "reject")
add(calls, "a range of three", log(present=[[3, 9, 12]]), "reject")
add(calls, "a range from 0", log(present=[[0, 9]]), "reject")
add(calls, "1,001 ranges", log(present=[[n * 2 + 1, n * 2 + 1] for n in range(1001)]), "reject")
add(calls, "201 calls", log(calls=[{**private, "id": n} for n in range(1, 202)]), "reject")
add(calls, "no cursor", {"version": 1, "requestId": R, "calls": []}, "reject")
add(calls, "calls missing", {"version": 1, "requestId": R, "cursor": "a"}, "reject")

ranges = [
    {"name": "none", "ids": [], "ranges": []},
    {"name": "one", "ids": [5], "ranges": [[5, 5]]},
    {"name": "in a row", "ids": [5, 6, 7], "ranges": [[5, 7]]},
    {"name": "gaps, in any order", "ids": [9, 3, 4, 7, 10], "ranges": [[3, 4], [7, 7], [9, 10]]},
    {"name": "the same twice", "ids": [3, 3, 4], "ranges": [[3, 4]]},
]

number_key = [
    {"name": name, "number": number, "key": key} for name, number, key in [
        ("with a country code", "+44 7700 900123", "7700900123"),
        ("the way it is dialled at home", "07700 900123", "7700900123"),
        ("brackets, dots, dashes and a slash", "(020) 7946.00-00/", "2079460000"),
        ("a short code", "60 606", "60606"),
        ("three digits", "112", "112"),
        ("two digits", "12", None),
        ("a sender name", "VM-HDFCBK", None),
        ("a sender name with digits", "BX-560070", None),
        ("a name", "Anna Kapoor", None),
        ("two pluses", "++447700900123", None),
        ("a plus in the middle", "44+7700900123", None),
        ("only signs", "+ - ( )", None),
        ("empty", "", None),
        ("21 digits", "123456789012345678901", None),
    ]
]

people = [
    {"id": 1, "name": "zoe Lin", "starred": True, "numbers": ["+44 7700 900111"]},
    {"id": 2, "name": "Anna Kapoor", "starred": False, "numbers": ["+44 7700 900123", "020 7946 0000"]},
    {"id": 3, "name": "Rohan Anand-Kapoor", "starred": False, "numbers": ["100200"]},
    {"id": 4, "name": "Анна Петрова", "starred": False, "numbers": ["+7 999 123-45-67"]},
    {"id": 5, "name": "anna kapoor", "starred": False, "numbers": ["+44 7700 900999"]},
]
search = {
    "contacts": people,
    "queries": [
        {"name": "everyone, starred first, then by name", "query": "", "ids": [1, 2, 5, 3, 4]},
        {"name": "the start of any word", "query": "kap", "ids": [2, 5, 3]},
        {"name": "every word, in any order", "query": "kapoor an", "ids": [2, 5, 3]},
        {"name": "a word after a hyphen", "query": "ANAND", "ids": [3]},
        {"name": "not the middle of a word", "query": "nna", "ids": []},
        {"name": "Cyrillic, any case", "query": "анна", "ids": [4]},
        {"name": "part of a number", "query": "900 1", "ids": [1, 2]},
        {"name": "a second number", "query": "7946", "ids": [2]},
        {"name": "one digit is not a number search", "query": "9", "ids": []},
        {"name": "digits with letters", "query": "anna 7", "ids": []},
    ],
}

out = {
    "format": "bridgey.contacts-sync.v1",
    "description": __doc__.strip().split("\n\n")[1],
    "request": request,
    "status": status,
    "contactsPage": contacts,
    "photos": photos,
    "callsPage": calls,
    "ranges": ranges,
    "numberKey": number_key,
    "search": search,
}
if __name__ == "__main__":
    OUT.write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print(len(request), len(status), len(contacts), len(photos), len(calls))
