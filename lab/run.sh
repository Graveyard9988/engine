set -eu
adb install -g lab/build/outputs/apk/debug/*.apk
adb logcat -c
adb shell am start -n lab.activityprobe/lab.Probe
for i in {1..75}; do
  if adb logcat -d -s ActivityProbe:I | grep -E 'PASS|FAIL'; then break; fi
  sleep 1
done
adb logcat -d -s ActivityProbe:I python.stderr:V AndroidRuntime:E
adb logcat -d -s ActivityProbe:I | grep PASS
