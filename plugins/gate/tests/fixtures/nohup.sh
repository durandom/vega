# Run the real detached cleanup, then notify only this test of its completion.
exec /usr/bin/python3 -c '
import os,socket,subprocess,sys
status=subprocess.run(sys.argv[1:]).returncode
with socket.socket(socket.AF_UNIX,socket.SOCK_DGRAM) as completion:
 completion.sendto(str(status).encode(),os.path.join(os.environ["FAKE_LOG"],"cleanup.sock"))
sys.exit(status)
' "$@"
