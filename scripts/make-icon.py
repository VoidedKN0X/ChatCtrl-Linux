# The app icon from the Android launcher (Ctrl Island, 2.10): the object layer on the violet tile.
#   python3 -I scripts/make-icon.py <android app/src/main/res/> data/icons/com.vknxworks.ChatCtrl.png
import sys
from PIL import Image, ImageDraw
res, out = sys.argv[1], sys.argv[2]
S = 4 * 256
# Tile: the adaptive icon's background layer (ic_launcher_tile.xml), a vertical gradient from y=18 to y=90 of 108.
top, bot = (0x8B, 0x6C, 0xF6), (0xC4, 0xB0, 0xFF)
full = 108
vis0, vis = 18, 72  # the visible 72dp of the 108dp layers
tile = Image.new('RGBA', (S, S))
d = ImageDraw.Draw(tile)
for y in range(S):
    yy = vis0 + vis * (y + 0.5) / S
    f = min(1, max(0, (yy - 18) / 72))
    c = tuple(round(top[i] + (bot[i] - top[i]) * f) for i in range(3)) + (255,)
    d.line([(0, y), (S, y)], fill=c)
obj = Image.open(res + 'mipmap-xxxhdpi/ic_launcher_object.webp').convert('RGBA')
k = obj.width / full
obj = obj.crop((round(vis0 * k), round(vis0 * k), round((vis0 + vis) * k), round((vis0 + vis) * k))).resize((S, S), Image.LANCZOS)
tile.alpha_composite(obj)
mask = Image.new('L', (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle([0, 0, S - 1, S - 1], radius=58 * 4, fill=255)
tile.putalpha(mask)
tile.resize((256, 256), Image.LANCZOS).save(out)
