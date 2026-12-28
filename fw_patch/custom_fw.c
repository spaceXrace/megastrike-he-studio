/*
 * Keychron G6 HE 8K (nRF54LM20A Cortex-M33) — Custom Firmware Cave Payload
 * Linked at 0x20000820..0x20000fff (2,016 B executable MCUboot header padding).
 * Dedicated RW RAM carved at 0x2007f800..0x2007fbff (1,024 B from top of heap).
 *
 * Features compiled in:
 *   1. Click Intent (2-Regime: slow-creep velocity gate + anti-shock/slam verifier)
 *      - Hook 1 (0x2001e412): sample tap before stock <=6 mV skip
 *      - Hook 2 (0x2001dd9c): press gate with exact stock hysteresis
 *      - Optional 256 us (3.9 kHz) fast-scan boost at 0x2001df28
 *   2. PureVector (16-knot smooth polar directional sensitivity + optional rotation)
 *      - Hook 3 (0x2005274c vtable): PAW3950 read_burst wrapper (USB + 2.4G + BLE)
 *   3. Live Vendor HID Config & Telemetry (cmd 0x6B jump-table slot 0x200208e0)
 *      - Works over BOTH USB wired and 2.4 GHz wireless!
 *
 * Compiled with:
 *   clang --target=thumbv8m.main-none-eabi -mcpu=cortex-m33 -mfloat-abi=soft -Os
 */

#include <stdint.h>
#include "custom_algorithms.h"

/* =========================================================================
 * Stock Firmware Symbols (v1.0.11+0 layout, RAM base 0x20000800)
 * ========================================================================= */
#define FW_GRTC_READY_FLAG   ((volatile uint8_t  *)0x20058598u)
#define FW_GRTC_READ_US      ((uint64_t (*)(void))0x20035e15u)
#define FW_PAW_READ_BURST    ((int (*)(int16_t *, int16_t *))0x20019a45u)
#define FW_SEND_B4_REPLY     ((void (*)(const uint8_t *))0x2001f5f9u)
#define FW_RRAM_WRITE        ((int (*)(uint32_t, const void *, uint32_t))0x200321b9u)

/* Unused 2 KiB RRAM page (0x0001f800..0x0001ffff): outside MCUboot (0..0x1e000),
 * outside slot0/slot1 (0x20000..0x1e4000), and outside Keychron NVS (0x1e4000..0x1fd000).
 * Survives reboots, power-cycles, and even OTA flashes without ever needing to re-flash! */
#define CUSTOM_PERSIST_ADDR  0x0001f800u

#define FW_HALL_RAW_MV       ((volatile uint16_t *)0x20061ad4u) /* u16[2] */
#define FW_HALL_FLT_MV       ((volatile uint16_t *)0x20061ad0u) /* u16[2] */
#define FW_HALL_LAST_PROC_MV ((volatile uint16_t *)0x20059790u) /* u16[2] */
#define FW_HALL_PRESSED      ((volatile uint8_t  *)0x20063273u) /* u8[2]  */
#define FW_HALL_FLAG_6D      ((volatile uint8_t  *)0x2006326du) /* u8[2], cmd 0x65 byte 9 */
#define FW_HALL_FAST_SCAN    ((volatile uint8_t  *)0x2006326au) /* u8: 1 = 256 us fast scan */
#define FW_HALL_CFG_BASE     ((volatile uint8_t  *)0x20059794u) /* 2 * 0x1a B; +0x04 = rest_mv */
#define FW_OPTICAL_BTN_BITS  ((volatile uint8_t  *)0x20061c33u) /* bit0=LMB opt, bit1=RMB opt */

/* Carved RW SRAM block (1,024 B at 0x2007f800..0x2007fbff) */
#define CUSTOM_RAM_ADDR      0x2007f800u

typedef struct {
    uint32_t        magic;
    ci_config_t     ci_cfg;
    pv_config_t     pv_cfg;
    pv_state_t      pv_st;
    uint32_t        ci_pass_cnt[2];
    uint32_t        ci_block_cnt[2];
    uint32_t        pv_call_cnt;
    uint32_t        layout_ver;
    ci_chan_state_t ci_ch[2];
} custom_ram_t;

#define CRAM ((custom_ram_t *)CUSTOM_RAM_ADDR)

/* =========================================================================
 * Baked-In Defaults (overridden at build time by build_custom_fw.py via
 * this exact struct in .rodata, or live at runtime via cmd 0x6B!)
 * ========================================================================= */
typedef struct {
    uint32_t    cfg_magic;       /* 0x43464731 = "CFG1" for patcher discovery */
    ci_config_t ci_default;
    pv_config_t pv_default;
} baked_defaults_t;

typedef struct {
    uint32_t    magic;           /* CUSTOM_PERSIST_MAGIC = 0x47364850 ("G6HP") */
    uint32_t    ver;             /* CUSTOM_LAYOUT_VER */
    ci_config_t ci_cfg;          /* 24 B */
    pv_config_t pv_cfg;          /* 40 B */
    uint32_t    checksum;        /* simple XOR+rotate integrity checksum */
} persist_record_t;

__attribute__((section(".rodata.defaults"), used, aligned(4)))
const baked_defaults_t g_defaults = {
    .cfg_magic = 0x43464731u,
    .ci_default = {
        /* Recommended Hall Strike defaults: 2000 mV/s velocity gate + Optical Fallback & Instant Release */
        .enabled           = 1u,
        .use_raw_mv        = 1u,
        .act_override_01   = 0u,     /* 0 = use Keychron Launcher setting; 2 = 0.02 mm SUPERSNIPE */
        .optical_fallback  = 1u,
        .window_us         = 8000u,  /* 8 ms pre-actuation speed window */
        .grace_us          = 0u,
        .vel_thresh_mv_s   = 2000,   /* blocks slow rests/creeps (<2000 mV/s); optical catches soft clicks */
        .shock_vel_mv_s    = 0,
        .shock_plunge_mv   = 0u,
        .shock_sustain_us  = 0u,
        .shock_rebound_mv  = 0u,
        .shock_pre_max_mv  = 0u,
    },
    .pv_default = {
        .enabled       = 0u,         /* enabled when profile baked in or via cmd 0x6B */
        .ema_shift     = 4u,         /* alpha = 1/16 (~2 ms @ 8 kHz) direction EMA */
        .idle_reset_us = 15000u,     /* 15 ms idle resets direction vector */
        .rot_cos_q14   = 16384,      /* 0.0 deg rotation */
        .rot_sin_q14   = 0,
        .gain_q15      = {
            32768u, 32768u, 32768u, 32768u, 32768u, 32768u, 32768u, 32768u,
            32768u, 32768u, 32768u, 32768u, 32768u, 32768u, 32768u, 32768u,
        },
    },
};

/* =========================================================================
 * Helpers (no libc memcpy/memset dependencies!)
 * ========================================================================= */
static __attribute__((noinline)) void zero_bytes(void *dst, uint32_t n) {
    uint8_t *p = (uint8_t *)dst;
    while (n--) {
        *p++ = 0u;
    }
}

static __attribute__((noinline)) void copy_bytes(void *dst, const void *src, uint32_t n) {
    uint8_t *d = (uint8_t *)dst;
    const uint8_t *s = (const uint8_t *)src;
    while (n--) {
        *d++ = *s++;
    }
}

static __attribute__((noinline)) uint32_t read_now_us(void) {
    return (*FW_GRTC_READY_FLAG == 1u) ? (uint32_t)FW_GRTC_READ_US() : 0u;
}

static __attribute__((noinline)) uint32_t persist_checksum(const persist_record_t *rec) {
    const uint32_t *w = (const uint32_t *)rec;
    uint32_t h = 0x811c9dc5u;
    /* Hash all words before trailing checksum field */
    for (uint32_t i = 0u; i < (sizeof(persist_record_t) / 4u) - 1u; i++) {
        h ^= w[i];
        h *= 0x01000193u;
    }
    return h;
}

static __attribute__((noinline)) custom_ram_t *ensure_init(void) {
    custom_ram_t *ram = CRAM;
    if (ram->magic != CUSTOM_FW_MAGIC || ram->layout_ver != CUSTOM_LAYOUT_VER) {
        zero_bytes(ram, sizeof(*ram));
        const persist_record_t *saved = (const persist_record_t *)CUSTOM_PERSIST_ADDR;
        if (saved->magic == CUSTOM_PERSIST_MAGIC
            && (saved->ver == CUSTOM_LAYOUT_VER || saved->ver == 17u)
            && saved->checksum == persist_checksum(saved)) {
            copy_bytes(&ram->ci_cfg, &saved->ci_cfg, sizeof(ci_config_t) + sizeof(pv_config_t));
        } else {
            copy_bytes(&ram->ci_cfg, &g_defaults.ci_default, sizeof(ci_config_t) + sizeof(pv_config_t));
        }
        ram->magic = CUSTOM_FW_MAGIC;
        ram->layout_ver = CUSTOM_LAYOUT_VER;
    }
    return ram;
}

/* =========================================================================
 * HOOK 1: Hall Sample Tap (called from 0x2001e412 before <=6 mV deadband)
 *
 * At 0x2001e412 in stock 0x2001e064:
 *   r4 = ch (0=LMB, 1=RMB), r3 = raw_mv, r8 = flt_mv
 *   Stock stores raw_mv -> 0x20061ad4[ch], flt_mv -> 0x20061ad0[ch],
 *   then loads r2 = 0xffff for the skip check:
 *     ldr r3, [sp, #0x10]; ldrh r3, [r3]; cmp r3, r2; beq 0x2001e43e
 * If we return r2 = *(uint16_t*)0x20059790[ch] while in GRACE or SHOCK_WAIT,
 * `cmp r3, r2` matches and AUTOMATICALLY bypasses the <=6 mV skip!
 * ========================================================================= */
__attribute__((used, noinline))
uint32_t c_hook_hall_sample(uint32_t ch, uint32_t raw_mv, uint32_t flt_mv) {
    FW_HALL_RAW_MV[ch] = (uint16_t)raw_mv;
    FW_HALL_FLT_MV[ch] = (uint16_t)flt_mv;

    custom_ram_t *ram = ensure_init();
    ci_chan_state_t *cs = &ram->ci_ch[ch & 1u];
    uint16_t sample = ram->ci_cfg.use_raw_mv ? (uint16_t)raw_mv : (uint16_t)flt_mv;
    ci_record_sample(cs, sample, read_now_us());

    uint8_t st = cs->state;
    uint8_t opt = ((*FW_OPTICAL_BTN_BITS) >> ch) & 1u;
    uint8_t ov = ram->ci_cfg.act_override_01;
    if (st == CI_STATE_GRACE
        || (ram->ci_cfg.enabled && ov != 0u && ov < 10u)
        || (ram->ci_cfg.optical_fallback && (opt != FW_HALL_PRESSED[ch] || cs->opt_latched))) {
        /* Force bypass of stock <=6 mV skip for sub-0.10mm SUPERSNIPE, grace, or optical edge/holdoff */
        return (uint32_t)FW_HALL_LAST_PROC_MV[ch];
    }
    return 0xffffu;
}

__attribute__((naked, used))
void hook_hall_sample_trampoline(void) {
    __asm__ volatile (
        "push {r0, r1, r3, r12, lr}\n"
        "mov  r0, r4\n"     /* ch */
        "mov  r1, r3\n"     /* raw_mv */
        "mov  r2, r8\n"     /* flt_mv */
        "bl   c_hook_hall_sample\n"
        "mov  r2, r0\n"     /* return value into r2 (0xffff or last_proc_mv) */
        "pop  {r0, r1, r3, r12, pc}\n"
    );
}

/* =========================================================================
 * HOOK 2: Hall Press Helper Replacement (tail-branch from 0x2001dd9c)
 *
 * Signature matches stock 0x2001dd9c(uint32_t ch, uint32_t travel, uint32_t act)
 * Returns 1 ONLY on a newly-triggered 0 -> 1 press edge (stock RT entry behavior),
 * and writes FW_HALL_PRESSED[ch] (0x20063273[ch]).
 * ========================================================================= */
__attribute__((used))
uint32_t hook_hall_press(uint32_t ch, uint32_t travel, uint32_t act) {
    if (ch >= 2u) {
        return 0u;
    }
    custom_ram_t *ram = ensure_init();
    ci_chan_state_t *cs = &ram->ci_ch[ch];
    uint8_t cur_pressed = FW_HALL_PRESSED[ch];

    /* Actuation & hysteresis: Keychron Launcher setting untouched; optional firmware override
     * (`act_override_01` in 0.01 mm, e.g. 2 = 0.02 mm SUPERSNIPE) active only while Hall Strike is ON. */
    uint32_t eff_act = act;
    uint32_t reset_thr = 0u;
    if (eff_act != 0u) {
        uint8_t ov = ram->ci_cfg.enabled ? ram->ci_cfg.act_override_01 : 0u;
        if (ov != 0u) {
            eff_act = ov;
            if (ov < 10u && travel != 0u) {
                *FW_HALL_FAST_SCAN = 1u; /* engage 3.9 kHz fast scan on first 0.01 mm movement */
            }
        } else if (eff_act <= 9u) {
            eff_act = 10u;
        }
        reset_thr = (eff_act > 30u) ? (eff_act - 5u)
                  : (eff_act > 15u) ? (eff_act - 3u)
                  : (eff_act > 1u)  ? (eff_act - 1u)
                  : 0u;
    }

    /* Determine what stock firmware wants (pressed=1 vs released=0) */
    uint8_t stock_want;
    if (cur_pressed || cs->state != CI_STATE_IDLE) {
        stock_want = (eff_act != 0u && travel > reset_thr) ? 1u : 0u;
    } else {
        stock_want = (eff_act != 0u && travel >= eff_act) ? 1u : 0u;
    }

    uint16_t cur_sample_mv = ram->ci_cfg.use_raw_mv ? FW_HALL_RAW_MV[ch] : FW_HALL_FLT_MV[ch];
    uint8_t opt_pressed = ((*FW_OPTICAL_BTN_BITS) >> ch) & 1u;

    uint8_t prev_state = cs->state;
    uint8_t new_pressed = ci_evaluate_press(
        cs,
        &ram->ci_cfg,
        stock_want,
        opt_pressed,
        cur_sample_mv,
        read_now_us()
    );

    uint8_t new_state = cs->state;
    FW_HALL_FLAG_6D[ch] = new_state;
    if (new_state != prev_state) {
        if (new_state == CI_STATE_PASSED) ram->ci_pass_cnt[ch]++;
        else if (new_state == CI_STATE_SUPPRESSED && prev_state != CI_STATE_PASSED) ram->ci_block_cnt[ch]++;
    }

    FW_HALL_PRESSED[ch] = new_pressed;
    return (!cur_pressed && new_pressed);
}

/* =========================================================================
 * HOOK 3: Optical Sensor X/Y Transform (vtable 0x2005274c -> PAW3950 read_burst)
 * ========================================================================= */
__attribute__((used))
int hook_paw_read_burst(int16_t *dx, int16_t *dy) {
    int ret = FW_PAW_READ_BURST(dx, dy);
    if (!ret) {
        return 0;
    }
    custom_ram_t *ram = ensure_init();
    ram->pv_call_cnt++;
    pv_transform_xy(&ram->pv_st, &ram->pv_cfg, dx, dy, read_now_us());
    return ret;
}

/* =========================================================================
 * HOOK 4: Live Vendor HID Tuning & Telemetry (cmd 0x6B jump table 0x200208e0)
 *
 * Request (0xB3 report): [0xB3, 0x6B, subcmd, payload...]
 * Reply   (0xB4 report): [0xB4, 0x6B, subcmd, status, payload...]
 *   subcmd 0x00: GET_CI_STATUS -> magic(4) + ci_config_t(20) + pass[2](8) + block[2](8) + last_vel[2](8)
 *   subcmd 0x01: SET_CI_CONFIG -> copies payload into ram->ci_cfg
 *   subcmd 0x02: GET_PV_CONFIG -> magic(4) + pv_config_t(40) + pv_call_cnt(4)
 *   subcmd 0x03: SET_PV_CONFIG -> copies payload into ram->pv_cfg (and resets EMA/rem)
 *   subcmd 0x04: RESET_STATS   -> zeroes pass/block/pv counters
 * ========================================================================= */
__attribute__((used, noinline))
void c_cmd6b_handler(const uint8_t *args, uint32_t args_len) {
    custom_ram_t *ram = ensure_init();
    uint8_t resp[64];
    zero_bytes(resp, sizeof(resp));
    resp[0] = 0xB4u;
    resp[1] = 0x6Bu;
    uint8_t sub = (args_len >= 1u) ? args[0] : 0u;
    resp[2] = sub;
    resp[3] = 0u; /* status = OK */

    switch (sub) {
    case 0u:
        copy_bytes(&resp[4], &ram->magic, 4u + sizeof(ci_config_t));
        copy_bytes(&resp[8u + sizeof(ci_config_t)], ram->ci_pass_cnt, 16u);
        *(int32_t *)&resp[24u + sizeof(ci_config_t)] = ram->ci_ch[0].last_vel_mv_s;
        *(int32_t *)&resp[28u + sizeof(ci_config_t)] = ram->ci_ch[1].last_vel_mv_s;
        *(uint16_t *)&resp[56] = ram->ci_ch[0].last_lead_us;
        *(uint16_t *)&resp[58] = ram->ci_ch[1].last_lead_us;
        *(uint32_t *)&resp[60] = ram->layout_ver;
        break;
    case 1u:
        if (args_len >= 1u + sizeof(ci_config_t)) {
            copy_bytes(&ram->ci_cfg, &args[1], sizeof(ci_config_t));
            *(uint16_t *)&ram->ci_ch[0].state = 0u;
            *(uint16_t *)&ram->ci_ch[1].state = 0u;
        } else {
            resp[3] = 1u;
        }
        break;
    case 2u:
        *(uint32_t *)&resp[4] = ram->magic;
        copy_bytes(&resp[8], &ram->pv_cfg, sizeof(pv_config_t));
        *(uint32_t *)&resp[8u + sizeof(pv_config_t)] = ram->pv_call_cnt;
        break;
    case 3u:
        if (args_len >= 1u + sizeof(pv_config_t)) {
            copy_bytes(&ram->pv_cfg, &args[1], sizeof(pv_config_t));
            zero_bytes(&ram->pv_st, sizeof(pv_state_t));
        } else {
            resp[3] = 1u;
        }
        break;
    case 4u:
        zero_bytes(ram->ci_pass_cnt, 20u);
        break;
    case 5u:
        if (args_len >= 6u) {
            uint32_t addr = *(const uint32_t *)&args[1];
            uint32_t n = args[5];
            if (n > 56u) n = 56u;
            copy_bytes(&resp[4], (const void *)addr, n);
        } else {
            resp[3] = 1u;
        }
        break;
    case 6u: {
        /* Persist current Hall Strike + Polar Aim RAM config to unused RRAM page 0x0001f800! */
        persist_record_t rec;
        rec.magic = CUSTOM_PERSIST_MAGIC;
        rec.ver = CUSTOM_LAYOUT_VER;
        copy_bytes(&rec.ci_cfg, &ram->ci_cfg, sizeof(ci_config_t) + sizeof(pv_config_t));
        rec.checksum = persist_checksum(&rec);
        int rc = FW_RRAM_WRITE(CUSTOM_PERSIST_ADDR, &rec, sizeof(rec));
        resp[3] = (rc == 0) ? 0u : 2u;
        break;
    }
    default:
        resp[3] = 0xFFu;
        break;
    }

    FW_SEND_B4_REPLY(resp);
}

__attribute__((naked, used))
void cmd6b_trampoline(void) {
    __asm__ volatile (
        "mov  r0, r1\n"          /* args = buf + 1 */
        "mov  r1, r2\n"          /* args_len = len - 1 */
        "bl   c_cmd6b_handler\n"
        "ldr  r3, =0x2002089b\n" /* stock epilogue: add sp,#0x54; pop {r4-r11,pc} */
        "bx   r3\n"
    );
}
