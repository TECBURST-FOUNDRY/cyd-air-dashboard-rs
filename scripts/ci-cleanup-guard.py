#!/usr/bin/env python3
"""CI cleans up after itself: fail when a workflow stores something without a
lifetime, or stores what nobody needs.

    python3 scripts/ci-cleanup-guard.py              check .github/ of this repository
    python3 scripts/ci-cleanup-guard.py --self-test  prove every check fails on a bad fixture

Checks, per step of every workflow and composite action:

  upload      actions/upload-artifact without retention-days, or with more than
              7 days; an image tarball (*.tar*, oci, name "image") uploaded on
              pull requests or never deleted by a later job; a report (sbom,
              coverage, test results, playwright, findings) uploaded on green
              pull-request runs
  records     docker/build-push-action or bake-action without
              DOCKER_BUILD_RECORD_UPLOAD=false (it uploads a .dockerbuild
              artifact on every build, with the repository's retention)
  sbom        anchore/sbom-action without upload-artifact: false
  cache       saved from pull-request refs: actions/cache (use restore + save),
              actions/cache/save without a gate, setup-go without cache: false,
              setup-node/-python with a literal cache, setup-dotnet cache: true,
              setup-uv enable-cache without save-cache, Swatinem/rust-cache
              without save-if, golangci-lint-action without skip-save-cache,
              trivy-action without an explicit cache; cache-to type=gha on
              pull requests (the registry is the place for layers; type=gha
              from the integration branch only, where the build job must not
              hold packages: write)
  schedule    a workflow with on: schedule that is not on the default branch
              (GitHub fires schedules only from there); needs GH_TOKEN and
              GITHUB_REPOSITORY in CI, skipped locally without them
  publish     images or packages pushed without a cleanup: a workflow with
              ghcr-cleanup-action / delete-package-versions on the default
              branch, or a comment "# ci-cleanup: central OWNER/REPO" naming the
              housekeeping repository that cleans them

A pull-request gate is an if: (job and step together) that is certainly
false on a pull request: the expression is evaluated with github.event_name
'pull_request' and github.ref 'refs/pull/N/merge', everything else unknown, so
`github.ref == 'refs/heads/dev'` gates and `!(github.event_name == 'push')`
does not. A workflow without a pull_request trigger needs none. A deliberate exception: "# ci-cleanup:
ignore[<check>] <reason>" on the step's first line or the line above it.

Python 3 standard library only: the runner image has no YAML module, so the
scanner reads the indentation of well-formed workflow files (actionlint runs
first and guarantees that). Canonical copy: SVE-Videouberwachung-GmbH/sve-cluster,
scripts/ci-cleanup-guard.py; every other copy is identical.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request

VERSION = "3"

UNKNOWN = object()  # a value the guard cannot know before the run


class Expr:
    """GitHub expression evaluator, three-valued: what a pull-request run sees
    for github.event_name and github.ref is known, everything else (steps.*,
    inputs.*, matrix.*, env.*, needs.*, status functions) is UNKNOWN. A gate
    counts only when the expression is certainly false (or empty) on a pull
    request: !(github.event_name == 'push' && ...) is NOT a gate."""

    PR = {"github.event_name": "pull_request", "github.ref": "refs/pull/1/merge",
          "github.ref_name": "1/merge", "github.ref_type": "branch", "github.event.pull_request": True}
    TOKEN = re.compile(r"\s*(\$\{\{|\}\}|&&|\|\||==|!=|<=|>=|[!()<>,]|'(?:[^']|'')*'|-?\d+(?:\.\d+)?|[A-Za-z_][\w.*-]*(?:\[[^\]]*\][\w.*-]*)*)")

    def __init__(self, text):
        text = text.strip()
        if text.startswith("${{") and text.endswith("}}") and text.count("${{") == 1:
            text = text[3:-2]
        self.toks, pos = [], 0
        while pos < len(text):
            m = self.TOKEN.match(text, pos)
            if not m or not m.group(1):
                if text[pos:].strip():
                    raise ValueError(f"cannot read expression at: {text[pos:pos + 20]!r}")
                break
            self.toks.append(m.group(1))
            pos = m.end()
        self.i = 0

    def value(self):
        v = self.or_()
        if self.i != len(self.toks):
            raise ValueError("trailing tokens")
        return v

    def peek(self):
        return self.toks[self.i] if self.i < len(self.toks) else None

    def take(self):
        self.i += 1
        return self.toks[self.i - 1]

    @staticmethod
    def truthy(v):
        return UNKNOWN if v is UNKNOWN else bool(v) and v != 0

    def or_(self):
        v = self.and_()
        while self.peek() == "||":
            self.take()
            w = self.and_()
            t = self.truthy(v)
            v = v if t is True else (w if t is False else (UNKNOWN if self.truthy(w) is not True else w))
        return v

    def and_(self):
        v = self.cmp()
        while self.peek() == "&&":
            self.take()
            w = self.cmp()
            t = self.truthy(v)
            v = v if t is False else (w if t is True else (w if self.truthy(w) is False else UNKNOWN))
        return v

    def cmp(self):
        v = self.unary()
        while self.peek() in ("==", "!=", "<", ">", "<=", ">="):
            op, w = self.take(), self.unary()
            if v is UNKNOWN or w is UNKNOWN or op not in ("==", "!="):
                v = UNKNOWN
            else:
                eq = (v.lower() == w.lower()) if isinstance(v, str) and isinstance(w, str) else v == w
                v = eq if op == "==" else not eq
        return v

    def unary(self):
        if self.peek() == "!":
            self.take()
            t = self.truthy(self.unary())
            return UNKNOWN if t is UNKNOWN else not t
        return self.atom()

    def atom(self):
        t = self.take()
        if t == "(":
            v = self.or_()
            self.take()  # )
            return v
        if t.startswith("'"):
            return t[1:-1].replace("''", "'")
        if re.fullmatch(r"-?\d+(\.\d+)?", t):
            return float(t)
        if t in ("true", "false"):
            return t == "true"
        if t == "null":
            return None
        if self.peek() == "(":
            self.take()
            args = []
            while self.peek() != ")":
                args.append(self.or_())
                if self.peek() == ",":
                    self.take()
            self.take()
            known = all(a is not UNKNOWN for a in args)
            f = t.lower()
            if f == "startswith" and known and len(args) == 2:
                return str(args[0]).lower().startswith(str(args[1]).lower())
            if f == "endswith" and known and len(args) == 2:
                return str(args[0]).lower().endswith(str(args[1]).lower())
            if f == "contains" and known and len(args) == 2 and isinstance(args[0], str):
                return str(args[1]).lower() in args[0].lower()
            if f == "format" and known:
                return re.sub(r"\{(\d+)\}", lambda m: str(args[1 + int(m.group(1))]), str(args[0]))
            return UNKNOWN
        return self.PR.get(t, UNKNOWN)


def on_pull_request(*exprs):
    """The combined if: of a job and a step on a pull request: True, False or
    UNKNOWN. An empty if: runs."""
    result = True
    for e in exprs:
        if not e.strip():
            continue
        try:
            t = Expr.truthy(Expr(e).value())
        except (ValueError, IndexError):
            t = UNKNOWN
        if t is False:
            return False
        if t is UNKNOWN:
            result = UNKNOWN
    return result


def pr_value(text):
    """A with: value as a pull request sees it (UNKNOWN when it depends on the run)."""
    if "${{" not in text:
        return text
    try:
        return Expr(text).value()
    except (ValueError, IndexError):
        return UNKNOWN


IMAGE_PATH = re.compile(r"\.(tar|oci)(\.(gz|zst|xz))?\b|(^|/)(images?|oci)/?$", re.I)
IMAGE_NAME = re.compile(r"^(images?|oci)$", re.I)
REPORT_ARTIFACT = re.compile(r"sbom|coverage|test-?results|playwright|junit|findings|report", re.I)
PUSH_CMD = re.compile(
    r"\b(docker|podman|buildah) push\b|\bcrane (push|copy|cp|append)\b|\bskopeo copy\b"
    r"|\b(npm|pnpm|yarn) publish\b|\bdotnet nuget push\b|\bmvn( [^\n]*)? deploy\b"
)
CLEANUP_ACTION = re.compile(r"dataaxiom/ghcr-cleanup-action@|actions/delete-package-versions@")
CENTRAL = re.compile(r"#\s*ci-cleanup:\s*central\s+([\w.-]+/[\w.-]+)")
IGNORE = re.compile(r"#\s*ci-cleanup:\s*ignore\[([a-z,-]+)\]\s+\S")
DELETES_ARTIFACT = re.compile(r"delete-artifact@|-X\s*DELETE[^\n]*actions/artifacts|artifacts/\$\{?\w+\}?[^\n]*-X\s*DELETE")


class Step:
    def __init__(self, path, line, text, job_if, job_env, wf_env):
        self.path, self.line, self.text = path, line, text
        self.job_if, self.job_env, self.wf_env = job_if, job_env, wf_env
        self.uses = scalar(text, "uses")
        self.step_if = scalar(text, "if")
        self.with_ = mapping(text, "with")
        self.env = mapping(text, "env")
        self.run = block(text, "run")

    def gated(self):
        if on_pull_request(self.job_if, self.step_if) is False:
            return True
        # A composite action cannot see the event; its caller decides through
        # an input (save: ${{ github.ref == 'refs/heads/dev' }}).
        return self.path.startswith(".github/actions/") and "inputs." in self.step_if

    def env_value(self, key):
        for e in (self.env, self.job_env, self.wf_env):
            if key in e:
                return e[key]
        return None


def strip(v):
    v = v.split(" #", 1)[0].strip() if not v.strip().startswith(("'", '"')) else v.strip()
    if len(v) >= 2 and v[0] == v[-1] and v[0] in "'\"":
        v = v[1:-1]
    return v


def indent(s):
    return len(s) - len(s.lstrip(" "))


def first_level(text):
    """Lines of a step block at the step's own key level, '- ' removed."""
    lines = text.split("\n")
    base = indent(lines[0]) + 2
    out = [(lines[0][base:], 0)]
    for i, ln in enumerate(lines[1:], 1):
        if ln.strip() and indent(ln) == base:
            out.append((ln[base:], i))
    return out, lines, base


def scalar(text, key):
    keys, _, _ = first_level(text)
    for k, _ in keys:
        m = re.match(rf"{re.escape(key)}:\s*(.*)$", k)
        if m and m.group(1) not in ("|", ">", "|-", ">-"):
            return strip(m.group(1))
    return ""


def mapping(text, key):
    keys, lines, base = first_level(text)
    for k, i in keys:
        if re.match(rf"{re.escape(key)}:\s*$", k):
            out = {}
            child = None
            last = None
            for ln in lines[i + 1:]:
                if not ln.strip() or ln.lstrip().startswith("#"):
                    continue
                if indent(ln) <= base:
                    break
                child = child or indent(ln)
                if indent(ln) == child:
                    m = re.match(r"\s*([\w.-]+):\s*(.*)$", ln)
                    if m:
                        last = m.group(1)
                        block_scalar = m.group(2) in ("|", ">", "|-", ">-")
                        out[last] = "" if block_scalar else strip(m.group(2))
                        if not block_scalar:
                            last = None
                elif last and indent(ln) > child:
                    # a block scalar (path: |): its lines, newline-separated
                    out[last] = (out[last] + "\n" + ln.strip()).lstrip("\n")
            return out
    return {}


def block(text, key):
    keys, lines, base = first_level(text)
    for k, i in keys:
        m = re.match(rf"{re.escape(key)}:\s*(.*)$", k)
        if m:
            body = [m.group(1)] if m.group(1) not in ("|", ">", "|-", ">-") else []
            for ln in lines[i + 1:]:
                if ln.strip() and indent(ln) <= base:
                    break
                body.append(ln)
            return "\n".join(body)
    return ""


def triggers(lines):
    for i, ln in enumerate(lines):
        m = re.match(r"^(on|'on'|\"on\"|true):\s*(.*)$", ln)
        if not m:
            continue
        if m.group(2):
            return set(re.findall(r"[a-z_]+", m.group(2)))
        out = set()
        for ln2 in lines[i + 1:]:
            if ln2.strip() and indent(ln2) == 0:
                break
            m2 = re.match(r"^  ([a-z_]+):", ln2)
            if m2:
                out.add(m2.group(1))
        return out
    return set()


def top_env(lines, start, level):
    """env: mapping directly under the line `start` at key indent `level`."""
    out = {}
    for i in range(start + 1, len(lines)):
        ln = lines[i]
        if ln.strip() and indent(ln) < level:
            break
        if indent(ln) == level and re.match(r"\s*env:\s*$", ln):
            for ln2 in lines[i + 1:]:
                if ln2.strip() and indent(ln2) <= level:
                    break
                m = re.match(r"\s*([\w.-]+):\s*(.*)$", ln2)
                if m and indent(ln2) == level + 2:
                    out[m.group(1)] = strip(m.group(2))
    return out


def steps_of(path, text):
    lines = text.split("\n")
    wf_env = {}
    for i, ln in enumerate(lines):
        if re.match(r"^env:\s*$", ln):
            for ln2 in lines[i + 1:]:
                if ln2.strip() and indent(ln2) == 0:
                    break
                m = re.match(r"^  ([\w.-]+):\s*(.*)$", ln2)
                if m:
                    wf_env[m.group(1)] = strip(m.group(2))
    jobs = []  # (start line, job indent)
    in_jobs = False
    for i, ln in enumerate(lines):
        if re.match(r"^(jobs|runs):\s*$", ln):
            in_jobs = True
            continue
        if in_jobs and ln.strip() and indent(ln) == 0:
            in_jobs = False
        if in_jobs and re.match(r"^  [\w-]+:\s*$", ln):
            jobs.append(i)
    if re.search(r"^runs:\s*$", text, re.M):
        jobs = [i for i, ln in enumerate(lines) if re.match(r"^runs:\s*$", ln)]
    out = []
    for n, j in enumerate(jobs):
        end = jobs[n + 1] if n + 1 < len(jobs) else len(lines)
        level = indent(lines[j]) + 2
        job_if, job_env, steps_at = "", top_env(lines, j, level), None
        for i in range(j + 1, end):
            ln = lines[i]
            if indent(ln) == level and ln.strip().startswith("if:"):
                job_if = strip(ln.strip()[3:])
            if indent(ln) == level and re.match(r"\s*steps:\s*$", ln):
                steps_at = i
        if steps_at is None:
            continue
        starts = []
        step_indent = None
        for i in range(steps_at + 1, end):
            ln = lines[i]
            if not ln.strip() or ln.lstrip().startswith("#"):
                continue
            if indent(ln) < level or (indent(ln) == level and not ln.lstrip().startswith("- ")):
                end = i
                break
            if ln.lstrip().startswith("- ") and (step_indent is None or indent(ln) == step_indent):
                step_indent = indent(ln)
                starts.append(i)
        for k, s in enumerate(starts):
            e = starts[k + 1] if k + 1 < len(starts) else end
            body = "\n".join(lines[s:e]).rstrip()
            st = Step(path, s + 1, body, job_if, job_env, wf_env)
            st.above = lines[s - 1] if s > 0 else ""
            out.append(st)
    return out


def ignored(step, check):
    for ln in (step.above, step.text.split("\n")[0]):
        m = IGNORE.search(ln)
        if m and check in m.group(1).split(","):
            return True
    return False


def number(v):
    return int(v) if re.fullmatch(r"\d+", v or "") else None


def check_files(files, default_branch_has=None):
    """files: {path: text}. default_branch_has(path) -> bool|None (None = unknown)."""
    findings = []
    publishes, cleans, central = [], False, None

    def bad(step, check, msg):
        if not ignored(step, check):
            findings.append((step.path, step.line, check, msg))

    for path, text in sorted(files.items()):
        lines = text.split("\n")
        trig = triggers(lines)
        on_pr = bool(trig & {"pull_request", "pull_request_target", "merge_group"}) or path.startswith(".github/actions/")
        if CLEANUP_ACTION.search(text):
            cleans = cleans or path
        m = CENTRAL.search(text)
        if m:
            central = m.group(1)
        if "schedule" in trig and default_branch_has is not None:
            has = default_branch_has(path)
            if has is False:
                findings.append((path, 1, "schedule",
                                 "on: schedule, but this file is not on the default branch: GitHub never runs it. "
                                 "Put housekeeping in the central repository or land the file on the default branch"))
        for st in steps_of(path, text):
            u = st.uses.split("@")[0]
            w = st.with_
            gated = st.gated() or not on_pr
            if u == "actions/upload-artifact":
                ret = w.get("retention-days", "")
                desc = f"{w.get('name', '')} {w.get('path', '')}"
                is_image = any(IMAGE_PATH.search(p.strip()) for p in w.get("path", "").split("\n")) \
                    or IMAGE_NAME.search(w.get("name", ""))
                if not ret:
                    bad(st, "upload", "upload-artifact without retention-days (PR 3, integration branch 7, hand-over 1)")
                elif number(ret) is not None and number(ret) > 7:
                    bad(st, "upload", f"retention-days: {ret} is above the table (PR 3, integration branch 7, hand-over 1)")
                if REPORT_ARTIFACT.search(desc):
                    is_image = False
                if is_image:
                    if not gated:
                        bad(st, "upload", "image tarball uploaded on pull requests: build, scan and push in one job, "
                                          "or hand it over on the integration branch only")
                    if not DELETES_ARTIFACT.search(text):
                        bad(st, "upload", "image tarball artifact that no later job deletes after its push")
                elif REPORT_ARTIFACT.search(desc) and not gated and "failure()" not in f"{st.job_if} {st.step_if}":
                    bad(st, "upload", "report uploaded on green pull-request runs: upload it if: failure(), "
                                      "or once per integration-branch run")
            if u in ("docker/build-push-action", "docker/bake-action"):
                if (st.env_value("DOCKER_BUILD_RECORD_UPLOAD") or "").lower() != "false":
                    bad(st, "records", "build records (.dockerbuild artifacts) uploaded on every build: "
                                       "set env DOCKER_BUILD_RECORD_UPLOAD: false")
                cache_to = w.get("cache-to", "")
                pr_cache_to = pr_value(cache_to)
                if "type=gha" in cache_to and on_pr and not st.gated() and \
                        (pr_cache_to is UNKNOWN or "type=gha" in str(pr_cache_to or "")):
                    bad(st, "cache", "image layer cache written from pull requests (cache-to type=gha): "
                                     "type=registry,ref=<image>:buildcache, or type=gha only from the integration branch")
                push = w.get("push", "false").lower()
                if push != "false":
                    publishes.append(st)
            if u == "anchore/sbom-action" and w.get("upload-artifact", "true").lower() != "false":
                bad(st, "sbom", "sbom-action uploads an artifact by default: upload-artifact: false, "
                                "attach the SBOM to the image instead")
            if u == "actions/cache" and on_pr and not st.gated() and w.get("lookup-only", "") != "true":
                bad(st, "cache", "actions/cache saves from pull requests too: actions/cache/restore, "
                                 "plus actions/cache/save gated to the integration branch")
            if u == "actions/cache/save" and not gated:
                bad(st, "cache", "actions/cache/save runs on pull requests: gate it to the integration branch")
            if u == "actions/setup-go" and on_pr and w.get("cache", "true") == "true":
                bad(st, "cache", "setup-go saves its module cache from every ref: cache: false, "
                                 "or an expression that is false on pull requests")
            if u in ("actions/setup-node", "actions/setup-python") and on_pr and w.get("cache") and "${{" not in w["cache"]:
                bad(st, "cache", f"{u} cache: {w['cache']} saves from pull requests too: "
                                 "an expression that is empty on pull requests, or restore/save")
            if u == "actions/setup-dotnet" and on_pr and w.get("cache", "false") == "true":
                bad(st, "cache", "setup-dotnet cache: true saves from pull requests too")
            if u == "astral-sh/setup-uv" and on_pr and w.get("enable-cache", "auto") == "true" and "save-cache" not in w:
                bad(st, "cache", "setup-uv enable-cache without save-cache saves from pull requests too")
            if u == "Swatinem/rust-cache" and on_pr and "save-if" not in w:
                bad(st, "cache", "rust-cache without save-if saves from pull requests too")
            if u == "golangci/golangci-lint-action" and on_pr and "skip-cache" not in w and "skip-save-cache" not in w:
                bad(st, "cache", "golangci-lint-action saves its cache from pull requests: "
                                 "skip-save-cache: ${{ github.event_name == 'pull_request' }}")
            if u == "aquasecurity/trivy-action" and on_pr and "cache" not in w:
                bad(st, "cache", "trivy-action caches its DB under a new key every day from every ref: "
                                 "set cache: explicitly (false, or an expression false on pull requests)")
            if st.run and PUSH_CMD.search(st.run):
                publishes.append(st)
    if publishes and not cleans and not central:
        st = publishes[0]
        if not ignored(st, "publish"):
            findings.append((st.path, st.line, "publish",
                             "publishes images or packages but nothing cleans them up: a scheduled cleanup on the "
                             "default branch, or '# ci-cleanup: central OWNER/REPO' naming the housekeeping repository"))
    if cleans and default_branch_has is not None and default_branch_has(cleans) is False and not central:
        findings.append((cleans, 1, "publish", "the cleanup workflow is not on the default branch, so it never runs"))
    return findings


def read_repo(root):
    files = {}
    for sub in (".github/workflows", ".github/actions"):
        d = os.path.join(root, sub)
        for dirpath, _, names in os.walk(d):
            for n in names:
                if n.endswith((".yml", ".yaml")) and (sub.endswith("workflows") or n.startswith("action.")):
                    p = os.path.join(dirpath, n)
                    with open(p, encoding="utf-8") as f:
                        files[os.path.relpath(p, root)] = f.read()
    return files


def default_branch_lookup():
    token, repo = os.environ.get("GH_TOKEN"), os.environ.get("GITHUB_REPOSITORY")
    if not token or not repo:
        return None
    api = os.environ.get("GITHUB_API_URL", "https://api.github.com")

    def get(url):
        req = urllib.request.Request(url, headers={"Authorization": f"Bearer {token}",
                                                   "Accept": "application/vnd.github+json"})
        try:
            with urllib.request.urlopen(req, timeout=20) as r:
                return r.status, json.load(r)
        except urllib.error.HTTPError as e:
            return e.code, None

    code, meta = get(f"{api}/repos/{repo}")
    if code != 200:
        print(f"::error::cannot read repository {repo} (HTTP {code}); the job needs contents: read")
        sys.exit(2)
    branch = meta["default_branch"]

    def exists(path):
        code, _ = get(f"{api}/repos/{repo}/contents/{urllib.parse.quote(path)}?ref={urllib.parse.quote(branch)}")
        if code not in (200, 404):
            print(f"::error::cannot read {path} on {branch} (HTTP {code})")
            sys.exit(2)
        return code == 200
    return make_lookup(target_branch(os.environ), branch, exists)


def target_branch(env):
    """The branch this run's change lands on: the base of a pull request, or
    the pushed branch."""
    if env.get("GITHUB_BASE_REF"):
        return env["GITHUB_BASE_REF"]
    if env.get("GITHUB_REF", "").startswith("refs/heads/"):
        return env.get("GITHUB_REF_NAME", "")
    return ""


def make_lookup(target, default, exists):
    """default_branch_has(path): a file is on the default branch when the run
    targets that branch (the change lands there with this file), or when it is
    already there."""
    cache = {}

    def has(path):
        if target == default:
            return True
        if path not in cache:
            cache[path] = exists(path)
        return cache[path]
    return has


def report(findings):
    for path, line, check, msg in findings:
        print(f"::error file={path},line={line},title=ci-cleanup {check}::{msg}")
    return 1 if findings else 0


BAD = {
    ".github/workflows/ci.yml": """name: CI
on:
  pull_request:
  push:
    branches: [dev]
jobs:
  build:
    runs-on: x
    steps:
      - uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v1
        with:
          name: report
          path: out/
      - uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v1
        with:
          name: image
          path: image.tar
          retention-days: 1
      - uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v1
        with:
          name: logs
          path: logs/
          retention-days: 30
      - uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v1
        with:
          name: playwright-report
          path: playwright-report/
          retention-days: 3
      - uses: docker/build-push-action@0000000000000000000000000000000000000000 # v1
        with:
          push: ${{ github.event_name == 'push' }}
          cache-to: type=gha,mode=max
      - uses: anchore/sbom-action@0000000000000000000000000000000000000000 # v1
      - uses: actions/cache@0000000000000000000000000000000000000000 # v1
        with:
          path: x
          key: k
      - uses: actions/cache/save@0000000000000000000000000000000000000000 # v1
        with:
          path: x
          key: k
      - uses: actions/cache@0000000000000000000000000000000000000000 # v1
        if: ${{ !(github.event_name == 'push' && github.ref == 'refs/heads/main') }}
        with:
          path: z
          key: z
      - uses: actions/setup-go@0000000000000000000000000000000000000000 # v1
        with:
          go-version-file: go.mod
      - uses: actions/setup-node@0000000000000000000000000000000000000000 # v1
        with:
          cache: npm
      - uses: Swatinem/rust-cache@0000000000000000000000000000000000000000 # v1
      - uses: golangci/golangci-lint-action@0000000000000000000000000000000000000000 # v1
      - uses: aquasecurity/trivy-action@0000000000000000000000000000000000000000 # v1
        with:
          input: image
""",
    ".github/workflows/rescan.yml": """name: Rescan
on:
  schedule:
    - cron: '0 3 * * 1'
jobs:
  scan:
    runs-on: x
    steps:
      - run: echo
""",
}

GOOD = {
    ".github/workflows/ci.yml": """name: CI
on:
  pull_request:
  push:
    branches: [dev, main]
env:
  DOCKER_BUILD_RECORD_UPLOAD: false
jobs:
  build:
    runs-on: x
    steps:
      - name: Report on failure
        if: failure()
        uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v1
        with:
          name: playwright-report
          path: playwright-report/
          retention-days: ${{ github.event_name == 'pull_request' && 3 || 7 }}
      - uses: docker/build-push-action@0000000000000000000000000000000000000000 # v1
        with:
          push: ${{ github.event_name == 'push' }}
          cache-to: type=registry,ref=ghcr.io/o/i:buildcache
      - uses: anchore/sbom-action@0000000000000000000000000000000000000000 # v1
        with:
          upload-artifact: false
      - uses: actions/cache/restore@0000000000000000000000000000000000000000 # v1
        with:
          path: x
          key: k
      - if: github.ref == 'refs/heads/dev'
        uses: actions/cache/save@0000000000000000000000000000000000000000 # v1
        with:
          path: x
          key: k
      - uses: actions/setup-go@0000000000000000000000000000000000000000 # v1
        with:
          cache: false
      - uses: actions/setup-node@0000000000000000000000000000000000000000 # v1
        with:
          cache: ${{ github.event_name != 'pull_request' && 'npm' || '' }}
      - uses: Swatinem/rust-cache@0000000000000000000000000000000000000000 # v1
        with:
          save-if: ${{ github.ref == 'refs/heads/dev' }}
      - uses: aquasecurity/trivy-action@0000000000000000000000000000000000000000 # v1
        with:
          cache: false
      # ci-cleanup: ignore[cache] the job runs once a week, the cache is the point
      - uses: actions/cache@0000000000000000000000000000000000000000 # v1
        with:
          path: y
          key: y
  handover:
    if: github.event_name == 'push'
    runs-on: x
    steps:
      - uses: actions/upload-artifact@0000000000000000000000000000000000000000 # v1
        with:
          name: image
          path: image.tar
          retention-days: 1
  publish:
    needs: handover
    runs-on: x
    steps:
      - run: |
          crane push image.tar ghcr.io/o/i:sha
          gh api -X DELETE "repos/$REPO/actions/artifacts/$ID"
""",
    ".github/actions/go-cached/action.yml": """name: Go with a cache
inputs:
  save:
    default: 'false'
runs:
  using: composite
  steps:
    - uses: actions/cache@0000000000000000000000000000000000000000 # v1
      if: inputs.save == 'true'
      with:
        path: x
        key: k
    - uses: actions/cache/restore@0000000000000000000000000000000000000000 # v1
      if: inputs.save != 'true'
      with:
        path: x
        key: k
""",
    ".github/workflows/container-cleanup.yml": """name: Container cleanup
on:
  schedule:
    - cron: '0 3 * * 1'
jobs:
  cleanup:
    runs-on: x
    steps:
      - uses: dataaxiom/ghcr-cleanup-action@0000000000000000000000000000000000000000 # v1
""",
}


def self_test():
    failures = 0
    on_default = {".github/workflows/container-cleanup.yml"}
    got = check_files(BAD, lambda p: p in on_default)
    want = {
        ("upload", "without retention-days"): 1,
        ("upload", "image tarball uploaded on pull requests"): 1,
        ("upload", "no later job deletes"): 1,
        ("upload", "retention-days: 30"): 1,
        ("upload", "report uploaded on green"): 2,
        ("records", "DOCKER_BUILD_RECORD_UPLOAD"): 1,
        ("cache", "cache-to type=gha"): 1,
        ("sbom", "upload-artifact: false"): 1,
        ("cache", "actions/cache saves"): 2,
        ("cache", "actions/cache/save runs"): 1,
        ("cache", "setup-go"): 1,
        ("cache", "setup-node"): 1,
        ("cache", "rust-cache"): 1,
        ("cache", "golangci-lint-action"): 1,
        ("cache", "trivy-action"): 1,
        ("schedule", "not on the default branch"): 1,
        ("publish", "nothing cleans"): 1,
    }
    for (check, needle), n in want.items():
        hits = [f for f in got if f[2] == check and needle in f[3]]
        if len(hits) != n:
            print(f"FAIL bad fixture: {check} '{needle}': {len(hits)} finding(s), want {n}")
            failures += 1
        else:
            print(f"ok   bad fixture: {check} '{needle}'")
    explained = sum(want.values())
    if len(got) != explained:
        print(f"FAIL bad fixture: {len(got)} findings, {explained} expected:")
        for f in got:
            print("     ", f)
        failures += 1
    # Gates: certainly false on a pull request, or not a gate.
    for expr, want in (
        ("github.ref == 'refs/heads/dev'", False),
        ("${{ github.event_name == 'push' && github.ref == 'refs/heads/dev' }}", False),
        ("github.event_name != 'pull_request'", False),
        ("startsWith(github.ref, 'refs/tags/')", False),
        ("${{ !(github.event_name == 'push' && github.ref == 'refs/heads/main') }}", True),
        ("github.event_name != 'push' || github.ref != 'refs/heads/main'", True),
        ("env.PUBLISH == 'true' && github.event_name != 'pull_request'", False),
        ("env.PUBLISH == 'true'", UNKNOWN),
        ("failure()", UNKNOWN),
        ("always() && github.event_name == 'push'", False),
        ("matrix.image == 'backend'", UNKNOWN),
        ("", True),
    ):
        got = on_pull_request(expr)
        if got is not want:
            print(f"FAIL gate {expr!r}: {got!r}, want {want!r}")
            failures += 1
        else:
            print(f"ok   gate {expr!r}")
    for text, want in (
        ("${{ github.event_name != 'pull_request' && format('type=gha,scope={0},mode=max', matrix.image) || '' }}", ""),
        ("${{ github.event_name == 'pull_request' && 'type=gha,mode=max' || '' }}", "type=gha,mode=max"),
    ):
        got = pr_value(text)
        if got != want:
            print(f"FAIL value {text!r}: {got!r}, want {want!r}")
            failures += 1
        else:
            print(f"ok   value on a pull request: {want!r}")
    # A new schedule: fine in a pull request into the default branch, a
    # finding in one into dev while the default branch lacks the file.
    new = {".github/workflows/report.yml": BAD[".github/workflows/rescan.yml"]}
    nowhere = lambda p: False  # noqa: E731
    for env, want_n, what in (
        ({"GITHUB_BASE_REF": "main", "GITHUB_REF": "refs/pull/7/merge"}, 0, "pull request into main"),
        ({"GITHUB_REF": "refs/heads/main", "GITHUB_REF_NAME": "main"}, 0, "push to main"),
        ({"GITHUB_BASE_REF": "dev", "GITHUB_REF": "refs/pull/7/merge"}, 1, "pull request into dev"),
        ({"GITHUB_REF": "refs/heads/dev", "GITHUB_REF_NAME": "dev"}, 1, "push to dev"),
    ):
        n = len([f for f in check_files(new, make_lookup(target_branch(env), "main", nowhere)) if f[2] == "schedule"])
        if n != want_n:
            print(f"FAIL new schedule, {what}: {n} finding(s), want {want_n}")
            failures += 1
        else:
            print(f"ok   new schedule, {what}: {'passes' if not want_n else 'fails'}")
    got = check_files(GOOD, lambda p: p in on_default)
    if got:
        print("FAIL good fixture has findings:")
        for f in got:
            print("     ", f)
        failures += 1
    else:
        print("ok   good fixture: no findings")
    # A real repository on disk: the same checks through read_repo.
    with tempfile.TemporaryDirectory() as d:
        os.makedirs(os.path.join(d, ".github/workflows"))
        with open(os.path.join(d, ".github/workflows/ci.yml"), "w") as f:
            f.write(BAD[".github/workflows/ci.yml"])
        r = subprocess.run([sys.executable, os.path.abspath(__file__)], cwd=d,
                           capture_output=True, text=True, env={"PATH": os.environ.get("PATH", "")})
        if r.returncode != 1 or "::error file=.github/workflows/ci.yml" not in r.stdout:
            print(f"FAIL the command exits {r.returncode} on a bad repository, want 1:\n{r.stdout}{r.stderr}")
            failures += 1
        else:
            print("ok   the command fails on a bad repository")
    print("all passed" if not failures else f"{failures} failure(s)")
    return 1 if failures else 0


def main():
    if sys.argv[1:] == ["--self-test"]:
        sys.exit(self_test())
    if sys.argv[1:] == ["--version"]:
        print(VERSION)
        return
    files = read_repo(os.getcwd())
    findings = check_files(files, default_branch_lookup())
    if not findings:
        print(f"ci-cleanup guard v{VERSION}: {len(files)} file(s), no findings")
    sys.exit(report(findings))


if __name__ == "__main__":
    main()
