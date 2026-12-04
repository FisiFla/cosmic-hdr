# Steps for tools/vt-test.sh: HDR video in Chrome on the real HDR output.
#
# tools/browser-inner.sh twice: a local HDR10 clip (mpv first, as the
# reference), then an HDR video on YouTube. Chrome runs with a new, empty profile in
# the sandbox; nothing of the user's browser is touched.
B="$BOX/browser"; rm -rf "$B"; mkdir -p "$B/local" "$B/web"
OTHER="${VT_OTHER_OUTPUT:-DP-3}"
WAYLAND_DISPLAY="$SOCK" timeout 20 cosmic-randr disable "$OTHER" >> "$BOX/result.txt" 2>&1
sleep 3
snap "$OTHER disabled, before the browser"
echo "== local clip"
WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" "$ROOT/tools/browser-inner.sh" "$B/local" 2>&1 | cut -c1-400
snap "after the local clip"
# YouTube's embed page refuses to play without a referrer, so it is put in a
# frame on a page served from this machine. BROWSER_VIDEO= (empty) skips it.
video="${BROWSER_VIDEO-LXb3EKWsInQ}"
if [ -n "$video" ]; then
    echo "== YouTube video $video"
    cp "$B/local/hdr.webm" "$B/web/"
    mkdir -p "$B/site"
    cat > "$B/site/index.html" <<HTML
<!doctype html>
<html><head><meta charset="utf-8"><title>loading</title>
<style>html,body{margin:0;height:100%;background:#000;overflow:hidden}
#p{width:100vw;height:100vh;display:block;border:0}</style></head>
<body><div id="p"></div>
<script src="https://www.youtube.com/iframe_api"></script>
<script>
// The title ends up in the Wayland trace: playback state, quality, and
// whatever the player says about the stream.
let player;
function report() {
    let extra = "";
    for (const f of ["getVideoStats", "getStatsForNerds"]) {
        try { if (player[f]) extra += " " + f + "=" + JSON.stringify(player[f]()).slice(0, 300); }
        catch (e) { extra += " " + f + " failed"; }
    }
    document.title = "yt state " + player.getPlayerState() + " t " + player.getCurrentTime().toFixed(1)
        + " quality " + player.getPlaybackQuality()
        + " levels " + player.getAvailableQualityLevels().join("/") + extra;
}
function onYouTubeIframeAPIReady() {
    player = new YT.Player("p", {
        videoId: "$video", width: "100%", height: "100%",
        playerVars: { autoplay: 1, mute: 1, controls: 0, playsinline: 1 },
        events: {
            onReady: () => { player.mute(); player.playVideo(); player.setPlaybackQuality("hd2160"); setInterval(report, 1000); },
            onError: e => { document.title = "yt error " + e.data; },
        },
    });
}
</script></body></html>
HTML
    python3 -m http.server --bind 127.0.0.1 --directory "$B/site" 8719 > "$B/site.log" 2>&1 &
    server=$!
    sleep 1
    WAYLAND_DISPLAY="$SOCK" DISPLAY= SHOT_OUTPUT="$OUTPUT" BROWSER_SETTLE="${BROWSER_WEB_SETTLE:-30}" \
        "$ROOT/tools/browser-inner.sh" "$B/web" "http://127.0.0.1:8719/index.html" 2>&1 | grep -a '^chrome' | cut -c1-700
    kill $server 2>/dev/null
    echo "titles: $(grep -a -o 'set_title("yt[^"]*")' "$B/web/chrome.trace" | sort -u | tail -3 | cut -c1-600 | tr '\n' ' ')"
    snap "after the web video"
fi
