# dmg 창 배치(dmgbuild), build_mac.sh 의 make_dmg 가 -D app=<번들> -D background=<그림> 으로 부른다 (D3.22)
# 배경 = 화살표만(문구 없음, 언어 무관), 투명 바탕(다크 모드의 흰 아이콘 이름이 보이게), @2x 는 dmgbuild 가 옆 파일을 찾는다

app = defines["app"]  # noqa: F821
background = defines["background"]  # noqa: F821

format = "UDZO"
files = [app]
symlinks = {"Applications": "/Applications"}

window_rect = ((200, 200), (660, 400))
default_view = "icon-view"
icon_size = 128
text_size = 13
icon_locations = {
    "ZipMania.app": (180, 190),
    "Applications": (480, 190),
}

show_status_bar = False
show_tab_view = False
show_toolbar = False
show_pathbar = False
show_sidebar = False
show_icon_preview = False
