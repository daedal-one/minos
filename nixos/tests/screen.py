# Finds text on the screen of `machine` and clicks it. Read into the test scripts that need it.
def find(text):
    """The centre of a text on the screen, the last one if it is there more than once."""
    machine.screenshot("ocr")
    path = os.path.join(machine.out_dir, "ocr.png")
    with Image.open(path) as shot:
        grey = shot.convert("L")
    os.remove(path)
    grey = grey.resize((grey.width * 3, grey.height * 3), Image.Resampling.LANCZOS)
    found = None
    # In black on white: Tesseract misses buttons on their grey background otherwise.
    for threshold in (120, 100, 140):
        picture = grey.point(lambda v: 0 if v > threshold else 255)
        with tempfile.NamedTemporaryFile(suffix=".pgm") as file:
            picture.save(file, "PPM")
            file.flush()
            tsv = subprocess.run(["tesseract", file.name, "-", "--psm", "11", "tsv"], check=True, capture_output=True, text=True).stdout
        words = [w for w in csv.DictReader(tsv.splitlines(), delimiter="\t", quoting=csv.QUOTE_NONE) if (w["text"] or "").strip()]
        want = [w.strip(".") for w in text.split()]
        for i in range(len(words) - len(want) + 1):
            span = words[i:i + len(want)]
            if [w["text"].strip(".") for w in span] == want:
                left, top = int(span[0]["left"]), int(span[0]["top"])
                right = int(span[-1]["left"]) + int(span[-1]["width"])
                found = ((left + right) // 6, (top + int(span[0]["height"]) // 2) // 3)
        if found:
            break
    return found

def wait_for(text):
    for _ in range(15):
        if at := find(text):
            return at
        machine.sleep(1)
    machine.screenshot("missing")
    raise Exception(f"not on the screen: {text}")

def point(x, y):
    machine.qmp_client.send("input-send-event", {"events": [
        {"type": "abs", "data": {"axis": "x", "value": x * 32767 // 1280}},
        {"type": "abs", "data": {"axis": "y", "value": y * 32767 // 800}},
    ]})
    machine.sleep(1)

def press(button):
    for down in (True, False):
        machine.qmp_client.send("input-send-event", {"events": [{"type": "btn", "data": {"button": button, "down": down}}]})

def click_at(x, y):
    point(x, y)
    press("left")
    machine.sleep(1)
    # Off the window, so that the pointer covers no text.
    point(1270, 100)
    machine.sleep(1)

def click(text):
    click_at(*wait_for(text))
