# Logs a user in through greetd's socket, as cosmic-greeter does.
{ pkgs }:
pkgs.writeText "greetd-login.py" ''
  import json, os, socket, struct, sys

  sock_path, user, password = sys.argv[1], sys.argv[2], sys.argv[3]
  cmd = json.loads(sys.argv[4])
  env = json.loads(sys.argv[5])

  s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
  s.connect(sock_path)

  def rpc(req):
      raw = json.dumps(req).encode()
      s.sendall(struct.pack("=I", len(raw)) + raw)
      hdr = b""
      while len(hdr) < 4:
          chunk = s.recv(4 - len(hdr))
          if not chunk:
              raise RuntimeError("EOF from greetd")
          hdr += chunk
      (n,) = struct.unpack("=I", hdr)
      body = b""
      while len(body) < n:
          chunk = s.recv(n - len(body))
          if not chunk:
              raise RuntimeError("EOF body from greetd")
          body += chunk
      return json.loads(body.decode())

  _ = rpc({"type": "cancel_session"})
  r = rpc({"type": "create_session", "username": user})
  while r.get("type") == "auth_message":
      amt = r.get("auth_message_type")
      resp = password if amt in ("secret", "visible") else None
      r = rpc({"type": "post_auth_message_response", "response": resp})
  assert r.get("type") == "success", f"auth failed: {r}"
  r = rpc({"type": "start_session", "cmd": cmd, "env": env})
  assert r.get("type") == "success", f"start_session failed: {r}"
  s.close()
  os.system("pkill -TERM -u cosmic-greeter -x cosmic-greeter || pkill -TERM -u cosmic-greeter || true")
''
