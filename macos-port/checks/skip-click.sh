# M11 pre-check, run inside macos-port/iso.sh: macos-port/iso.sh '. macos-port/checks/skip-click.sh'
# A planted button with YouTube's skip class stands in for a real ad (signed out, ads are rare).
# It removes itself only on a trusted click, so the second skip finding nothing proves the first
# one clicked it the way a person would. Exits 0 on success.
yton >/dev/null || exit 2
ytplay dQw4w9WgXcQ >/dev/null
sleep 12
js='const b=document.createElement("button");b.className="ytp-skip-ad-button";b.textContent="Skip";b.style.cssText="position:fixed;left:120px;top:90px;width:120px;height:40px;z-index:2147483647";b.addEventListener("click",e=>{if(e.isTrusted)b.remove();});document.body.appendChild(b);'
ytraw "$(printf '{"id":5,"cmd":"player","args":{"op":"eval","js":%s}}' "$(printf '%s' "$js" | python3 -I -c 'import json,sys; print(json.dumps(sys.stdin.read()))')")" >/dev/null
sleep 1
ytraw '{"id":7,"cmd":"player","args":{"op":"skip_ad"}}' >/dev/null
sleep 3
ytraw '{"id":8,"cmd":"player","args":{"op":"skip_ad"}}' >/dev/null
sleep 2
skips=$(grep -o '"ev":"tui-skip","found":[a-z]*,"onBtn":[a-z]*' "$LOG" | tr '\n' ' ')
echo "$skips"
[ "$skips" = '"ev":"tui-skip","found":true,"onBtn":true "ev":"tui-skip","found":false,"onBtn":null ' ]
