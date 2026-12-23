"""Exercise the hosted receiver with a temporary database, certificate and mailbox."""
import base64
import http.client
import json
import os
from pathlib import Path
import smtplib
import socket
import ssl
import subprocess
import sys
import tempfile
import time

binary = Path(sys.argv[1]).resolve()

def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]

with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    api_port, smtp_port = port(), port()
    (root / "account-key").write_text("local-test-key")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                    "-keyout", "key", "-out", "cert", "-days", "1", "-subj", "/CN=localhost"],
                   cwd=root, stderr=subprocess.DEVNULL, check=True)
    public = subprocess.check_output(["openssl", "pkey", "-in", "key", "-pubout", "-outform", "DER"], cwd=root)
    env = dict(os.environ, PAUTOFILL_DB=str(root / "test.sqlite"), PAUTOFILL_MAIL_DOMAIN="codes.example",
               PAUTOFILL_ACCOUNT_KEY=str(root / "account-key"), PAUTOFILL_BROWSER_ENROLLMENT="1",
               SMTP_CERT=str(root / "cert"), SMTP_KEY=str(root / "key"), SMTP_HOST="127.0.0.1",
               PORT=str(api_port), SMTP_PORT=str(smtp_port))
    token = subprocess.check_output([binary, "issue-token"], env=env, text=True).strip()
    site = {"origin": "https://shop.example"}
    def call(path, token="", data=None, method="POST", expected=200):
        conn = http.client.HTTPConnection("127.0.0.1", api_port, timeout=5)
        conn.request(method, path, json.dumps(data), {"authorization": "Bearer " + token, "content-type": "application/json"})
        res = conn.getresponse()
        assert res.status == expected, (path, res.status, expected)
        if path == "/v1/listen" and res.status == 200:
            assert res.readline() == b"\n"
            return res
        raw = res.read()
        conn.close()
        return json.loads(raw) if raw and path != "/healthz" else raw
    def start():
        p = subprocess.Popen([binary, "serve"], env=env)
        for _ in range(100):
            try:
                if call("/healthz", method="GET") == b"ok": return p
            except OSError: pass
            time.sleep(.05)
        p.terminate()
        raise RuntimeError("receiver failed to start")
    def decrypt(stream):
        packet = json.loads(stream.readline())
        js = """const c=require('crypto'),fs=require('fs'),v=JSON.parse(fs.readFileSync(0));
const key=c.privateDecrypt({key:fs.readFileSync('key'),oaepHash:'sha256'},Buffer.from(v.key,'base64'));
const bytes=Buffer.from(v.cipher,'base64'), d=c.createDecipheriv('aes-256-gcm',key,Buffer.from(v.iv,'base64'));
d.setAuthTag(bytes.subarray(-16));process.stdout.write(Buffer.concat([d.update(bytes.subarray(0,-16)),d.final()]));"""
        return json.loads(subprocess.check_output(["node", "-e", js], input=json.dumps(packet).encode(), cwd=root))
    proc = start()
    try:
        call("/v1/aliases", "bad", site, expected=401)
        addr = call("/v1/aliases", token, site)["address"]
        proc.terminate(); proc.wait(); proc = start()
        assert call("/v1/aliases", token, site)["address"] == addr
        browser = call("/v1/browser", expected=201)["token"]
        call("/v1/listen", browser, site, expected=404)
        listener = dict(site, onboarding=True, publicKey=base64.b64encode(public).decode())
        stream = call("/v1/listen", token, listener)
        ctx = ssl.create_default_context(cafile=str(root / "cert"))
        with smtplib.SMTP("localhost", smtp_port, timeout=5) as smtp:
            smtp.ehlo()
            assert smtp.mail("sender@example.org")[0] == 530
            smtp.starttls(context=ctx); smtp.ehlo()
            assert smtp.mail("sender@example.org")[0] == 250
            assert smtp.rcpt("unknown@codes.example")[0] == 550
            smtp.rset()
            smtp.sendmail("sender@example.org", addr, "From: sender@example.org\r\nSubject: Verify\r\n\r\nYour code is 123456")
            event = decrypt(stream)
            assert event["kind"] == "otp" and event["value"] == "123456" and event["sender"] == "sender@example.org"
            stream.close()
            link = "https://mail-settings.google.com/mail/vf-example123"
            smtp.sendmail("forwarding-noreply@google.com", addr, "From: forwarding-noreply@google.com\r\nSubject: Confirm\r\n\r\n" + link)
            replay = call("/v1/listen", token, listener)
            assert decrypt(replay)["value"] == link
            replay.close()
        call("/v1/setup/finish", token, site, expected=204)
        call("/v1/account/exchange", "invalid", {"subject":"tester"}, expected=401)
        for plus, limit in [(False,5),(True,5000)]:
            grant = call("/v1/account/exchange", "local-test-key", {"subject":str(limit),"plus":plus})["token"]
            call("/v1/aliases", grant, site, expected=400)
            call("/v1/aliases", grant, {"scope":"account"})
            url = "/v1/authenticator-vault?format=2"
            assert call(url, grant, method="GET")["limit"] == limit
            payload = {"revision":0,"items":["a"*40]*limit}
            call(url,grant,payload,"PUT",204)
            call(url,grant,payload,"PUT",409)
            assert call(url,grant,method="GET")["items"] == payload["items"]
        day = call("/v1/account/exchange", "local-test-key", {"subject":"desk","plus":True})
        desk = call("/v1/account/exchange", "local-test-key", {"subject":"desk","plus":True,"desktop":True})
        year = 365 * 86400000
        assert year - 120000 < desk["expires"] - day["expires"] + 86400000 <= year + 120000
        assert desk["plus_expires"] < desk["expires"] and day["plus_expires"] == day["expires"]
        assert call("/v1/aliases", desk["token"], {"scope":"account"}) == call("/v1/aliases", day["token"], {"scope":"account"})
        listed = call("/v1/account/sessions", day["token"], method="GET")["sessions"]
        assert [s["current"] for s in listed] == [False, True] and all(s["plus"] for s in listed)
        call("/v1/account/sessions", token, method="GET", expected=403)
        call("/v1/account/session", token, method="DELETE", expected=403)
        call("/v1/account/sessions/" + listed[0]["id"], day["token"], method="DELETE", expected=204)
        call("/v1/aliases", desk["token"], {"scope":"account"}, expected=401)
        call("/v1/account/session", day["token"], method="DELETE", expected=204)
        call("/v1/account/sessions", day["token"], method="GET", expected=401)
        # Each connected inbox has its own address; both arrive on the account's stream, tagged.
        grant = call("/v1/account/exchange", "local-test-key", {"subject":"inboxes"})["token"]
        work = call("/v1/inboxes", grant, {"email":"Me@Work.example"})
        home = call("/v1/inboxes", grant, {"email":"me@home.example"})
        assert work["address"] != home["address"] and work["email"] == "me@work.example"
        call("/v1/inboxes", token, {"email":"me@work.example"}, expected=403)
        account = {"scope":"account","publicKey":base64.b64encode(public).decode()}
        call("/v1/setup/confirmation", grant, account, expected=204)
        stream = call("/v1/listen", grant, account)
        with smtplib.SMTP("localhost", smtp_port, timeout=5) as smtp:
            smtp.starttls(context=ctx)
            for inbox, code in [(work, "111222"), (home, "333444")]:
                smtp.sendmail("shop@example.org", inbox["address"], "From: shop@example.org\r\nSubject: Verify\r\n\r\nYour code is " + code)
                event = decrypt(stream)
                assert (event["value"], event["inbox"], event["sender"]) == (code, inbox["email"], "shop@example.org")
            smtp.sendmail("forwarding-noreply@google.com", home["address"], "From: forwarding-noreply@google.com\r\nSubject: Confirm\r\n\r\n" + link)
            assert decrypt(stream)["inbox"] == home["email"]
            conn = http.client.HTTPConnection("127.0.0.1", api_port, timeout=5)
            conn.request("POST", "/v1/setup/confirmation", json.dumps(account), {"authorization": "Bearer " + grant, "content-type": "application/json"})
            kept = decrypt(conn.getresponse())
            assert (kept["value"], kept["inbox"]) == (link, home["email"])
            call("/v1/inboxes", grant, {"email":"me@home.example"}, "DELETE", 204)
            smtp.ehlo(); smtp.mail("shop@example.org")
            assert smtp.rcpt(home["address"])[0] == 550
        stream.close()
        assert call("/v1/inboxes", grant, method="GET")["inboxes"] == [work]
        print("PASS: restart, isolated aliases, STARTTLS, SMTP, encrypted OTP, confirmation replay, tagged inboxes, account grants, vaults, desktop sessions and sign-out")
    finally:
        proc.terminate(); proc.wait()
