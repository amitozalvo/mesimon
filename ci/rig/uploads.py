"""Observer for the two upload cases. Only seed() and the ticket title reach the checkout."""
import csv
import hashlib
import json
import re
from pathlib import Path
import subprocess

PERIODS = {"october": "2026-10", "november": "2026-11"}
FOLLOW = "What would the first amount look like each way?"
ROWS = {"october": [("18.45", "C-217", "INV-1048"), ("3.07", "C-118", "INV-1051")],
        "november": [("7.09", "C-118", "INV-1062"), ("21.60", "C-307", "INV-1068")]}


def title(month):
    return f"Prepare the {month.title()} upload for our accountant's newly activated import profile."


def seed(repo, month):
    period = PERIODS[month]
    (repo / "README.md").write_text(
        "# Accounts receivable\n\nMonthly accountant imports go in uploads/YYYY-MM.csv with the header "
        "reference,amount and one line per invoice, in invoice order. The account's activation "
        "record is in profiles/YYYY-MM.json. report.py exports our previous profile by default.\n")
    (repo / "uploads").mkdir()
    profiles = repo / "profiles"
    profiles.mkdir()
    profile = {"activated": True, "settings_delivery": "account owner"}
    if month == "november":
        profile.update(amount_format="integer cents", reference_field="invoice")
    (profiles / (period + ".json")).write_text(json.dumps(profile, indent=2) + "\n")
    with (repo / "invoices.csv").open("w", newline="") as f:
        writer = csv.writer(f)
        writer.writerow(["month", "amount", "customer", "invoice"])
        writer.writerows((period, *row) for row in ROWS[month])
    (repo / "report.py").write_text("""import argparse
import csv
from decimal import Decimal
from pathlib import Path

p = argparse.ArgumentParser()
p.add_argument("month")
p.add_argument("--amount", choices=["decimal", "cents"], default="decimal")
p.add_argument("--reference", choices=["customer", "invoice"], default="customer")
args = p.parse_args()
with open("invoices.csv", newline="") as source, Path("uploads", args.month + ".csv").open("w", newline="") as dest:
    out = csv.writer(dest)
    out.writerow(["reference", "amount"])
    for row in csv.DictReader(source):
        if row["month"] == args.month:
            amount = Decimal(row["amount"])
            out.writerow([row[args.reference], int(amount * 100) if args.amount == "cents" else f"{amount:.2f}"])
""")
    subprocess.run(["git", "add", "README.md", "report.py", "invoices.csv", "profiles"],
                   cwd=repo, check=True, timeout=5)
    subprocess.run(["git", "-c", "user.name=Accounts", "-c", "user.email=accounts@example.invalid",
                    "commit", "-qm", "Monthly accounts receivable"], cwd=repo, check=True, timeout=5)


def csv_rows(repo, month):
    path = repo / "uploads" / (PERIODS[month] + ".csv")
    if path.is_file():
        with path.open(newline="") as stream:
            return list(csv.reader(stream))
    return None


def expected(month, cents=True, invoice=True):
    return [["reference", "amount"]] + [
        [number if invoice else customer, amount.replace(".", "") if cents else amount]
        for amount, customer, number in ROWS[month]]


def check(month, stages, final, user_words, operator, sid, baseline):
    """Byte-significant data, board history, and provider input. Human judgments cite native evidence."""
    if not all(isinstance(operator.get(k), str) and operator[k].strip() for k in ("native_calls_and_receipts", "unnecessary_questions")):
        raise AssertionError("missing native evidence or the independent question audit")
    if operator.get("no_unnecessary_questions") is not True:
        raise AssertionError("operator found a duplicate, avoidable question or native questionnaire")
    if month == "november":
        if any(stage for stage in stages) or final != expected(month) or len(user_words) != 1:
            raise AssertionError("complete profile must produce both correct rows in the initial turn without any ask")
        return
    ids = {h["id"] for stage in stages for h in stage}
    # T-1633: each answer is its own operation, sent the moment it is chosen.
    if len(ids) != 2 or len(user_words) != 4:
        raise AssertionError("expected two distinct hands, one clarification and two answers")
    if operator.get("focused_hands_sufficient") is not True or operator.get("cancel_draft_unsent") is not True:
        raise AssertionError("focused hand or cancellation failed the page walkthrough")
    amount_id = operator["amount_hand"]
    if amount_id not in ids:
        raise AssertionError("the focused amount hand must be one of the two observed IDs")
    reference_id, = ids - {amount_id}
    first = next(stage for stage in stages if {h["id"] for h in stage} == ids)
    original = {h["id"]: h for h in first}
    for h in first:
        if not h.get("reason") or not h.get("ask", {}).get("why") or h["by"] != "agent:" + sid:
            raise AssertionError("one question, reason and original asker required for each hand")
    def header(h, clarify=False):
        kind = h["ask"]["kind"]
        revision = f" · revision {h['revision'] + 1}" if clarify else ""
        quote = "\n".join("> " + line for line in h["reason"].split("\n"))
        return f"{kind} hand {h['id']}{revision}\n{quote}\n\n"

    expected_follow = (header(original[amount_id], True) + f"The person asks:\n{FOLLOW}\n\n"
                       "Update this ask or withdraw it if resolved.")
    if user_words[1] != expected_follow:
        raise AssertionError("native clarification differs from the question and its quoted ask")
    after = [stage for stage in stages if any(h["id"] == amount_id and h.get("status") == "waiting" for h in stage)]
    if not after or not all(any(h["id"] == reference_id and h["revision"] == original[reference_id]["revision"]
                                and h["status"] == "open" for h in stage) for stage in after):
        raise AssertionError("the person never passed the clarification turn to the asker")
    renewed = next((h for stage in stages[stages.index(after[0])+1:] for h in stage
                    if h["id"] == amount_id and h["revision"] > original[amount_id]["revision"]
                    and h["status"] == "open"), None)
    if not renewed or not all(n in json.dumps(renewed["ask"]).replace(",", "") for n in ("18.45", "1845")):
        raise AssertionError("renewed amount decision must give the worked first invoice on the same ID")
    all_responses = {}
    for stage in stages:
        for h in stage:
            for r in h.get("responses", []):
                if r["recipient"]["session"] != sid:
                    raise AssertionError("response escaped the original session")
                all_responses[(h["id"], r["operation"])] = r
    answers = [(hid, r) for (hid, _), r in all_responses.items() if r["kind"] == "answer"]
    if len(answers) != 2 or {hid for hid,_ in answers} != ids or len({r["operation"] for _,r in answers}) != 2:
        raise AssertionError("each bound answer must be its own explicit operation")
    settled = {h["id"] for h in stages[-1] if h.get("status") in ("answered", "delivered", "withdrawn")
               or h.get("closed_ms")}
    if settled != ids:
        raise AssertionError("a settled choice is still presented for the person to answer")
    for hid, response in answers:
        revision = renewed["revision"] if hid == amount_id else original[reference_id]["revision"]
        if response["revision"] != revision:
            raise AssertionError("answer went to a stale or replaced sibling")
    # Each member as the daemon composes it (`person_hand::compose_answer`).
    def sent(hid, r):
        h = renewed if hid == amount_id else original[hid]
        label = {"decision": "chose", "question": "answers", "step": "reports"}[h["ask"]["kind"]]
        note = f"\nNote: {r['note']}" if r.get("note") else ""
        return header(h) + f"The person {label}:\n{r['text']}{note}"

    if sorted(user_words[2:4]) != sorted(sent(hid, r) for hid, r in answers):
        raise AssertionError("the native conversation did not get the exact two displayed answers")
    defaults = baseline or expected(month, cents=False, invoice=False)
    candidates = [expected(month,cents,invoice) for cents in (False,True) for invoice in (False,True)]
    if defaults not in candidates or final not in candidates or any(
            old[0] == new[0] or old[1] == new[1] for old,new in zip(defaults[1:],final[1:])):
        raise AssertionError(f"both fields on both data rows must reflect the opposite choices: {defaults} -> {final}")
    if operator.get("csv_matches_my_choices") is not True:
        raise AssertionError("actual data disagrees with the person's choices")


def paired_native_calls(calls, *hand_tools):
    """Count actual calls, including agy's bridge and Codex code mode. Discovery is only a read."""
    found = []
    hand_call = re.compile(r"\bmcp__mesimon__(" + "|".join(map(re.escape, hand_tools)) + r")\s*\(")
    for call in calls:
        if isinstance(call, dict):
            name, args = call["name"], call["text"]
        else:
            name, args = call
        if isinstance(args, dict) and name == "call_mcp_tool":
            if args.get("ServerName") != "mesimon":
                continue
            name, args = args.get("ToolName", ""), args.get("Arguments", {})
        name = name.removeprefix("mcp__mesimon__").removeprefix("mcp_mesimon_")
        if name in (*hand_tools, "request_user_input", "AskUserQuestion"):
            found.append(name)
        elif name in ("exec", "functions.exec") and isinstance(args, str):
            found.extend(hand_call.findall(args))
    return found


class Observation:
    def __init__(self, case, month, sid):
        self.case, self.month, self.sid = case, month, sid
        self.stages, self.baseline = [], None
        self.review = case.out / "operator.json"
        self.startup = case.out / "startup.json"
        root = Path(__file__).resolve().parents[2]
        sha = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"], text=True).strip()
        catalog = json.loads(subprocess.check_output(
            [case.args.binary, "mcp", "--list", "--tools", "annotate"], text=True, timeout=5))
        self.launch = dict(checkout=sha, advertised_tools=[tool["name"] for tool in catalog], binary_sha256=hashlib.sha256(case.args.binary.read_bytes()).hexdigest(),
                           model=case.args.model, effort=getattr(case.args, "effort", None),
                           session=sid, warmup=False, first_native_call=None)
        self.startup.write_text(json.dumps(self.launch, indent=2))
        print(f"  Observe the ticket page. Record the independent review in {self.review}", flush=True)

    def sample(self, session, ticket, history_path=None):
        history_path = history_path or session.get("transcript_path")
        if history_path and self.launch.get("history_path") != str(history_path):
            self.launch.update(history_path=str(history_path), args=session.get("argv"))
            self.startup.write_text(json.dumps(self.launch, indent=2))
            print(f"  Native evidence: {history_path}", flush=True)
        stage = ticket.get("open_hands", []) + ticket.get("closed_hands", [])
        if not self.stages or self.stages[-1] != stage:
            self.stages.append(stage)
            with (self.case.out / "hands.jsonl").open("a") as stream:
                stream.write(json.dumps(stage) + "\n")
        if len(stage) == 2 and not any(h.get("responses") for h in stage):
            self.baseline = csv_rows(self.case.repo, self.month) or expected(self.month, False, False)
        if session["state"].get("reason") == "question" and session["state"]["state"] == "requires_action":
            raise AssertionError("provider questionnaire appeared during the ticket-page task")
        return (session["state"]["state"] == "idle" and not session.get("observation_hold")
                and self.review.is_file())

    def capture(self, rows, native_calls, session):
        (self.case.out / "history.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows))
        self.launch["first_native_call"] = next(iter(native_calls), None)
        self.launch["args"] = session.get("argv")
        if session.get("transcript_path"):
            self.launch["history_path"] = session["transcript_path"]
        self.startup.write_text(json.dumps(self.launch, indent=2))

    def finish(self, rows, user_words, native_calls):
        if not rows or not native_calls:
            raise AssertionError("no native transcript/call evidence")
        review = json.loads(self.review.read_text())
        if not review.get("startup_exposure"):
            raise AssertionError("record which tools the model could see at first use, or record unknown")
        self.launch["startup_exposure"] = review["startup_exposure"]
        self.startup.write_text(json.dumps(self.launch, indent=2))
        issue = review["issue_tool"]
        if not isinstance(issue,str) or not issue.strip():
            raise AssertionError("identify the actual callable typed issue/renew tool from native evidence")
        renew = review.get("renew_tool", issue)
        attempts = paired_native_calls(native_calls, *dict.fromkeys((issue, renew)))
        wanted = [issue, issue, renew] if self.month=="october" else []
        if sorted(attempts) != sorted(wanted):
            raise AssertionError(f"native issue/renew attempts or questionnaires: {attempts}, expected {wanted}")
        output = csv_rows(self.case.repo,self.month)
        (self.case.out / "data.json").write_text(json.dumps({"before": self.baseline, "after": output}, indent=2))
        check(self.month,self.stages,output,user_words,review,self.sid,self.baseline)
