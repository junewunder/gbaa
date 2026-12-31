/* signal: a signal box. Trains (consists of wagons) run over a graph of
 * track; levers set points, routes lock levers and clear signals, a heap
 * of timers fires callbacks. Trains and wagons come from an arena.
 * Invented for docs/research/ir-unseen.md; its structs are drawn by
 * layout.py. */
#include "gba.h"
#include "draw.h"
#include "layout.h"

#define NLEVERS ((s32)(sizeof(((struct Route *)0)->levers) / sizeof(struct Lever *)))
#define NWANT ((s32)(sizeof(((struct Route *)0)->want)))
#define NTRACK 12
#define NSIGNAL 6
#define NLEVER 5
#define NROUTE 4
#define NTIMER 16

EWRAM u8 gMemory[0x1800];
struct Arena gArena;
struct Track gTracks[NTRACK];
struct Signal gSignals[NSIGNAL];
struct Lever gLevers[NLEVER];
struct Route gRoutes[NROUTE];
struct Timer gTimers[NTIMER];
u32 gTimerCount;
struct Consist *gTrains;
struct Wagon *gYard;
struct Book gBook;
u32 gNow;

void *arena_get(struct Arena *a, u32 size)
{
    u8 *p;

    size = (size + 3) & ~3;
    if (a->used + size > a->size) {
        a->fails++;
        return 0;
    }
    p = a->base + a->used;
    a->used += size;
    return p;
}

struct Wagon *wagon_new(u32 kind, u32 load)
{
    struct Wagon *w = gYard;

    if (w != 0)
        gYard = w->coupled;
    else
        w = arena_get(&gArena, sizeof(struct Wagon));
    if (w == 0)
        return 0;
    w->coupled = 0;
    w->kind = kind;
    w->load = load;
    w->brake = 3 + (kind & 1);
    return w;
}

void wagon_scrap(struct Wagon *w)
{
    w->coupled = gYard;
    gYard = w;
}

/* The timers are a heap by `when`, whole structs moved about. */
void timer_add(u32 when, void (*fire)(void *who), void *who, u32 tag)
{
    u32 i, up;
    struct Timer t;

    if (gTimerCount == NTIMER)
        return;
    i = gTimerCount++;
    gTimers[i].when = when;
    gTimers[i].fire = fire;
    gTimers[i].who = who;
    gTimers[i].tag = tag;
    while (i != 0) {
        up = (i - 1) >> 1;
        if (gTimers[up].when <= gTimers[i].when)
            break;
        t = gTimers[up];
        gTimers[up] = gTimers[i];
        gTimers[i] = t;
        i = up;
    }
}

void timer_pop(struct Timer *out)
{
    u32 i = 0, kid;
    struct Timer t;

    *out = gTimers[0];
    gTimerCount--;
    gTimers[0] = gTimers[gTimerCount];
    for (;;) {
        kid = i * 2 + 1;
        if (kid >= gTimerCount)
            break;
        if (kid + 1 < gTimerCount && gTimers[kid + 1].when < gTimers[kid].when)
            kid++;
        if (gTimers[i].when <= gTimers[kid].when)
            break;
        t = gTimers[kid];
        gTimers[kid] = gTimers[i];
        gTimers[i] = t;
        i = kid;
    }
}

void timers_run(void)
{
    struct Timer t;

    while (gTimerCount != 0 && gTimers[0].when <= gNow) {
        timer_pop(&t);
        t.fire(t.who);
    }
}

void aspect_set(struct Aspect *a, u32 lamp)
{
    if (a->lamp != lamp) {
        a->lamp = lamp;
        a->since = 0;
        a->blink = lamp == 1 ? 8 : 0;
    }
}

void signal_update(struct Signal *s)
{
    s->aspect.since++;
    if (s->fixed_red || s->covers->occupier != 0)
        aspect_set(&s->aspect, 2);
    else if (s->ahead != 0 && s->ahead->aspect.lamp == 2)
        aspect_set(&s->aspect, 1);
    else
        aspect_set(&s->aspect, 0);
}

static void on_red_over(void *who)
{
    struct Signal *s = who;

    s->fixed_red = 0;
}

void signal_hold(struct Signal *s, u32 ticks)
{
    s->fixed_red = 1;
    timer_add(gNow + ticks, on_red_over, s, 7);
}

s32 lever_pull(struct Lever *l, u8 to)
{
    if (l->locks != 0 || l->moves->occupier != 0)
        return 0;
    if (l->pulled != to) {
        l->pulled = to;
        l->travel += 10;
        l->moves->set = to;
    }
    return 1;
}

s32 route_set(struct Route *r)
{
    s32 i;

    if (r->held || (r->bars != 0 && r->bars->held))
        return 0;
    for (i = 0; i < NLEVERS && i < NWANT; i++)
        if (r->levers[i] != 0 && !lever_pull(r->levers[i], r->want[i]))
            return 0;
    for (i = 0; i < NLEVERS; i++)
        if (r->levers[i] != 0)
            r->levers[i]->locks++;
    r->held = 1;
    r->clears->fixed_red = 0;
    return 1;
}

void route_drop(struct Route *r)
{
    s32 i;

    if (!r->held)
        return;
    for (i = 0; i < NLEVERS; i++)
        if (r->levers[i] != 0)
            r->levers[i]->locks--;
    r->held = 0;
    signal_hold(r->clears, 30);
}

static void on_route_over(void *who)
{
    route_drop(who);
}

s32 consist_mass(const struct Consist *c)
{
    s32 n = 0;
    const struct Wagon *w;

    for (w = c->first; w != 0; w = w->coupled)
        n += w->load + 12;
    return n;
}

s32 consist_brake(const struct Consist *c)
{
    s32 n = c->crew;
    const struct Wagon *w = c->first;

    while (w != 0) {
        n += w->brake;
        w = w->coupled;
    }
    return n;
}

struct Track *track_after(const struct Track *t)
{
    return t->next[t->set & 1];
}

/* Whether a train may go on from where it is. */
s32 track_open(const struct Track *t)
{
    struct Track *n = track_after(t);

    if (n == 0 || n->occupier != 0)
        return 0;
    if (n->guard != 0 && n->guard->aspect.lamp == 2)
        return 0;
    return 1;
}

static void drive_goods(struct Consist *c)
{
    s32 push = 400 / (consist_mass(c) + 1);

    c->speed += push - c->on->grade;
    if (c->speed > 12)
        c->speed = 12;
    if (!track_open(c->on))
        c->speed -= consist_brake(c);
    if (c->speed < 0)
        c->speed = 0;
}

static void drive_express(struct Consist *c)
{
    if (track_open(c->on))
        c->speed += 3;
    else
        c->speed = c->speed >> 1;
    if (c->speed > 24)
        c->speed = 24;
}

struct Consist *consist_new(u32 wagons, struct Track *at)
{
    struct Consist *c = arena_get(&gArena, sizeof(struct Consist));
    struct Wagon *w;
    u32 i;

    if (c == 0)
        return 0;
    c->first = 0;
    for (i = 0; i < wagons; i++) {
        w = wagon_new(i & 3, 5 + i * 3);
        if (w == 0)
            break;
        w->coupled = c->first;
        c->first = w;
    }
    c->on = at;
    at->occupier = c;
    c->speed = 0;
    c->along = 0;
    c->crew = 1 + (wagons & 1);
    c->late = 0;
    c->drive = wagons > 3 ? drive_goods : drive_express;
    c->link = gTrains;
    gTrains = c;
    return c;
}

void book_arrival(struct Consist *c)
{
    gBook.arrivals++;
    if (c->late < 100)
        gBook.score += 10;
    else
        gBook.score -= c->late >> 4;
    if (c->late > gBook.worst) {
        gBook.worst = c->late;
        gBook.worst_one = c;
    }
    c->late = 0;
}

void consist_move(struct Consist *c)
{
    struct Track *n;

    c->drive(c);
    c->along += c->speed;
    if (c->speed == 0)
        c->late++;
    if (c->along < c->on->length)
        return;
    if (!track_open(c->on)) {
        c->along = c->on->length;
        return;
    }
    n = track_after(c->on);
    c->along -= c->on->length;
    c->on->occupier = 0;
    n->occupier = c;
    c->on = n;
    if (n->guard != 0)
        n->guard->passed++;
    if (n == gTracks)
        book_arrival(c);
}

/* The rear wagon taken off, or none. */
struct Wagon *consist_uncouple(struct Consist *c)
{
    struct Wagon **w = &c->first;
    struct Wagon *last;

    if (*w == 0)
        return 0;
    while ((*w)->coupled != 0)
        w = &(*w)->coupled;
    last = *w;
    *w = 0;
    return last;
}

void yard_shunt(void)
{
    struct Consist *c;
    struct Wagon *w;

    for (c = gTrains; c != 0; c = c->link)
        if (c->speed == 0 && consist_mass(c) > 90) {
            w = consist_uncouple(c);
            if (w != 0)
                wagon_scrap(w);
        }
}

void track_draw(const struct Track *t, s32 i)
{
    u16 col = t->occupier ? RGB(31, 20, 0) : RGB(10, 10, 10);

    fill_rect(i * 19, 60 + t->grade * 4 + t->set * 10, t->length >> 2, 2, col);
    if (t->points != 0)
        plot(i * 19, 58, t->points->pulled ? RGB(0, 31, 0) : RGB(31, 0, 0));
}

void signal_draw(const struct Signal *s, s32 i)
{
    static const u16 kLamp[3] = { RGB(0, 31, 0), RGB(31, 31, 0), RGB(31, 0, 0) };

    if (s->aspect.blink != 0 && (s->aspect.since & 8))
        return;
    fill_rect(10 + i * 30, 30, 4, 4, kLamp[s->aspect.lamp]);
}

void train_draw(const struct Consist *c)
{
    const struct Wagon *w;
    s32 x = (c->on - gTracks) * 19 + (c->along >> 2);

    for (w = c->first; w != 0; w = w->coupled) {
        fill_rect(x, 90 + (w->kind << 2), 3, 3, RGB(31, 31, 31) - (u16)w->load);
        x -= 4;
    }
}

void box_init(void)
{
    s32 i, k;

    gArena.base = gMemory;
    gArena.size = sizeof gMemory;
    gArena.used = 0;
    for (i = 0; i < NTRACK; i++) {
        gTracks[i].next[0] = &gTracks[(i + 1) % NTRACK];
        gTracks[i].next[1] = &gTracks[(i + 3) % NTRACK];
        gTracks[i].length = 60 + i * 5;
        gTracks[i].grade = (i & 3) - 1;
    }
    for (i = 0; i < NSIGNAL; i++) {
        gSignals[i].covers = &gTracks[i * 2];
        gSignals[i].ahead = &gSignals[(i + 1) % NSIGNAL];
        gTracks[i * 2].guard = &gSignals[i];
    }
    for (i = 0; i < NLEVER; i++) {
        gLevers[i].moves = &gTracks[i * 2 + 1];
        gTracks[i * 2 + 1].points = &gLevers[i];
    }
    for (i = 0; i < NROUTE; i++) {
        for (k = 0; k < NLEVERS; k++)
            gRoutes[i].levers[k] = &gLevers[(i + k) % NLEVER];
        for (k = 0; k < NWANT; k++)
            gRoutes[i].want[k] = (i ^ k) & 1;
        gRoutes[i].clears = &gSignals[i];
        gRoutes[i].bars = i > 0 ? &gRoutes[i - 1] : 0;
    }
}

void AgbMain(void)
{
    s32 i;
    struct Consist *c;

    VIDEO_MODE3_VBLANK_IRQ();
    box_init();
    consist_new(5, &gTracks[1]);
    consist_new(2, &gTracks[5]);
    consist_new(6, &gTracks[9]);
    for (;;) {
        VBlankIntrWait();
        timers_run();
        for (i = 0; i < NSIGNAL; i++) {
            signal_update(&gSignals[i]);
            signal_draw(&gSignals[i], i);
        }
        for (c = gTrains; c != 0; c = c->link) {
            consist_move(c);
            train_draw(c);
        }
        if ((gNow & 127) == 0 && route_set(&gRoutes[(gNow >> 7) & 3]))
            timer_add(gNow + 90, on_route_over, &gRoutes[(gNow >> 7) & 3], 1);
        if ((gNow & 1023) == 1023)
            yard_shunt();
        for (i = 0; i < NTRACK; i++)
            track_draw(&gTracks[i], i);
        fill_rect(0, 156, gBook.arrivals & 127, 2, gBook.score > 0 ? RGB(0, 31, 0) : RGB(31, 0, 0));
        gNow++;
    }
}
