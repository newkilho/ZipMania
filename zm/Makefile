# zm.exe (콘솔 실행기) - MinGW-w64 gcc, 노트북에서 빌드 (D3.38)
#
#   mingw32-make          Release -> release\zm.exe + release\zm.dbg
#   mingw32-make clean

TOOLCHAIN ?= C:/winlibs/bin
CC      = $(TOOLCHAIN)/gcc
WINDRES = $(TOOLCHAIN)/windres
OBJCOPY = $(TOOLCHAIN)/objcopy
STRIP   = $(TOOLCHAIN)/strip

OBJDIR = obj
OUTDIR = release
TARGET = $(OUTDIR)/zm.exe

CFLAGS  = -Wall -Wextra -municode -DUNICODE -D_UNICODE -D_WIN32_WINNT=0x0A00 -finput-charset=UTF-8 \
          -Os -g -ffunction-sections -fno-ident
LDFLAGS = -mconsole -municode -Wl,--gc-sections

OBJS = $(OBJDIR)/main.o $(OBJDIR)/zm_res.o

all: $(TARGET)

$(OBJDIR) $(OUTDIR):
	-mkdir $@

$(OBJDIR)/main.o: src/main.c Makefile | $(OBJDIR)
	$(CC) $(CFLAGS) -c $< -o $@

$(OBJDIR)/zm_res.o: res/zm.rc ../app/icons/icon.ico Makefile | $(OBJDIR)
	$(WINDRES) -I res $< -o $@

# 심볼은 .dbg 로 빼고 strip, .gnu_debuglink 만 남김
$(TARGET): $(OBJS) | $(OUTDIR)
	$(CC) $(LDFLAGS) -o $@ $(OBJS)
	$(OBJCOPY) --only-keep-debug $@ $(OUTDIR)/zm.dbg
	$(STRIP) --strip-all $@
	$(OBJCOPY) --add-gnu-debuglink=$(OUTDIR)/zm.dbg $@

clean:
	-rm -rf $(OBJDIR) $(OUTDIR)

.PHONY: all clean
