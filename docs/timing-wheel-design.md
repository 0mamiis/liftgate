# 从网关启动到回调执行

时间轮决定在哪个刻度释放哪一份引用。单次定时器利用最后一次释放执行闭包。周期调度器利用每次入轮记录的析构排队和续期。业务逻辑在 Tokio worker 中运行。

读这套代码时，先区分**任务对象**和**一次入轮**。一个任务可以跨很多个周期存活。一次入轮有自己的截止时间、物理位置和生命周期。

## 全局视图

```mermaid
flowchart TD
    A[网关启动] --> B[加载配置并注册业务闭包]
    B --> C[核对任务列表]
    D[调度台保存策略] --> E[校验并持久化配置]
    C --> F[计算截止时间]
    E --> F
    F --> G[克隆任务 Arc 入轮]
    H[网关推进时钟] --> I[遍历跨过的桶]
    G --> I
    I -->|尚未到期| J[索引下移]
    J --> I
    I -->|到期| K[锁外释放本次入轮记录]
    K --> L[有效且空闲则排队]
    L -->|安排下一次| F
    L -->|有并发名额| M[worker 执行业务闭包]
    M --> N[记录结果并归还名额]
    N -->|需要重试且策略未变| F
```

| 组件与源码 | 拥有什么 | 为什么这样分 |
|---|---|---|
| [TimerIndex](../crates/liftgate-timing-wheel/src/index.rs) | 层、桶、游标、数字索引、绝对刻度 | 桶的运转不依赖任务类型、时钟来源或异步运行时 |
| [ReferenceWheel 与 TimingWheel](../crates/liftgate-timing-wheel/src/lib.rs) | 索引对应的强引用、入轮凭据、单次闭包 | 普通业务对象可以直接入轮，单次闭包有独立的取消和关闭语义 |
| [Scheduler](../crates/liftgate-scheduler/src/lib.rs) | 周期策略、任务表、队列、执行令牌、事件历史 | 续期、暂停、重试等规则不会进入底层轮 |
| [Runner](../crates/liftgate-task-runner/src/lib.rs) | 按组注册的闭包、Tokio worker 和执行令牌 | 业务耗时不占用推进时钟的锁，worker 异常退出也能归还名额 |
| [网关绑定](../crates/liftgate-server/src/scheduler.rs) | 单调时钟、配置文件、任务来源及业务实现 | 额度、清理、升级共享时钟，页面关闭后继续运行 |

共享所有权的设计来自 [netpoll-cpp 的 EntryPtr 和 CallbackEntry](https://github.com/acking-you/netpoll-cpp/blob/master/netpoll/net/inner/timing_wheel.h)。[C++ 的轮转代码](https://github.com/acking-you/netpoll-cpp/blob/master/netpoll/net/inner/timing_wheel.cc)用中间回调逐层投递。Liftgate 把中间路由交给数字索引。跨层期间对象引用保持原位，经过任意多层都只在最终到期时释放。

## 从入口找代码

1. [lg 的 main](../crates/liftgate/src/bin/lg.rs) 调用 [liftgate_tui::entry](../crates/liftgate-tui/src/lib.rs)。后台服务进程走 InternalDaemonServe，进入 [run_managed_serve → serve](../crates/liftgate-core/src/serve.rs)。
2. serve 启动 scheduler::run。网关加载 scheduler.json，创建 Scheduler 和 Runner。Runner::register 给任务组绑定闭包。注册本身不执行闭包。
3. specs 产生任务清单。reconcile 约每五秒核对名称、组、启动版本和首次延迟。保持不变的任务沿用原排期。这个五秒间隔不会触发额度读取或升级。
4. 用户在[调度台](../web/src/views/Scheduler.tsx)保存时，[客户端](../web/src/lib/api.ts)向 /api/telemetry/scheduler 发 POST。[服务端](../crates/liftgate-server/src/routes/telemetry_api.rs)鉴权后调用 Service::edit。校验、写盘成功后才 configure 并唤醒循环。读取快照用 GET。
5. 新增任务或改变策略会进入 Agenda::renew。网关在刻度边界、任务完成或收到唤醒时继续循环。Runner::advance_to 调用 Scheduler::advance_into，先 tick，再 dispatch。

## 用 1,392 秒走一遍

以 session-cleanup 为例，设置周期 1,392 秒、随机延迟 0。假设从刻度 0 开始，1 秒一格，按时推进，没有外部强引用或并发阻塞。

| 刻度 | 代码路径 | 调度台事件与实际动作 |
|---:|---|---|
| 0 | reconcile → renew → place → renew_at → schedule_at → arm_located → link | added、scheduled。进入 L2 的 21 号桶 |
| 1344 | advance_observed → link | cascade。下移到 L1 的 48 号桶，仍是同一份引用 |
| 1392 | advance_with → Placement::expire → Occurrence::drop → on_period | queued、scheduled。本次排队，下次到期设为 2784 |
| 1392 或稍后 | dispatch → Runner::advance_to → worker | running。调用清理闭包 |
| worker 结束 | Runner::next → Scheduler::finish | ok。归还名额，记录结果 |

### 如何计算截止时间

网关使用进程启动后的单调时间，单位为毫秒。底层时间轮只认识整数刻度。默认 tick 为 1,000 毫秒，可设为 250～5,000 毫秒。

```text
delay_secs = 本次使用的常规周期、首次延迟或重试延迟
jitter     = 从 0 到 min(随机延迟上限, delay_secs) 取一个整数
deadline   = now_ms + 1000 × (delay_secs + jitter)
tick       = max(向上取整(deadline / tick_ms), cursor + 1)
due        = tick × tick_ms
```

deadline 是请求的截止时间，due 是轮能够交付的刻度边界。先加延迟再向上取整，避免在两个刻度之间注册时提前触发。例如从 748.686 秒开始，截止时间是 2140.686 秒，排在第 2141 秒。量化延迟为 314 毫秒。系统休眠、并发排队或持有强引用还可能继续推迟执行。网关按毫秒采样，单次 after 的参数则直接是 tick。

### 如何选层和下移

L1 槽数可设为 32、64、128 或 256。更高层每层固定 64 槽，按需要创建。默认配置下 L1、L2、L3 的单桶跨度分别是 1、64、4096 秒。UI 层号从 1 开始，桶号从 0 开始。

location 比较绝对到期刻度和游标，找到两者最高的不同位。默认每 6 位对应一层。两者处于同一个 64 秒区间时，直接使用 L1 的低 6 位。否则先放入能够区分两者的上层桶。

```text
1392 = 21 × 64 + 48
L2 #21 覆盖 [1344, 1408)
到 1344 时，deadline > cursor，重新 link 到 L1 #48
到 1392 时，deadline <= cursor，输出到期索引
```

同样延迟从 tick 3000 起算会跨过 4096，路径变为 L3 #1 → L2 #4 → L1 #40，最终在 tick 4392 到期。层数取决于绝对边界。进程休眠后一次跨过多个桶时，每层最多遍历一圈。已过期节点直接交付，历史不会补造中间下移事件，也不保证不同逾期刻度之间的交付顺序。

### 桶里存了什么

桶保存双向链表的首尾索引。每个节点用 16 字节存截止刻度和前后两个 u32 索引。桶号标识一个时间区间，slot 则标识一条入轮记录。很多 slot 可以属于同一个桶。

```text
L2 #21 → slot → routes[slot] → 本次记录 + Arc<Recurring>
                                            ↑
                                  任务表也持有同一对象
```

下移只重连节点。Ticket 用轮标识、slot 和入轮序号定位一份引用。另一只轮、回收后复用的 slot、同一对象的另一次入轮都不能冒用这个凭据。业务名称只出现在上层任务表、回调和历史中。

## 所有权决定执行时机

### 单次闭包

```rust
use liftgate_timing_wheel::TimingWheel;

let mut wheel = TimingWheel::new(64, 0).unwrap();
let handle = wheel.after(1392, || println!("到期")).unwrap();
wheel.advance_to(1000);
assert!(wheel.renew(600, &handle));
wheel.advance_to(1392);
assert!(handle.upgrade().is_some());
wheel.advance_to(1600);
assert!(handle.upgrade().is_none());
```

after 返回 Weak。renew 将同一个对象再放进一个桶，旧桶仍有效，所以只能延长寿命。第 1392 秒释放第一份引用，第 1600 秒释放最后一份，Timer::drop 调用闭包一次。已有业务 Arc 时，ReferenceWheel::insert(delay, &entry) 同时适用于首次入轮和续期。

- Weak 本身不延迟执行。升级得到的强引用会延迟析构。Weak 能否升级仅说明对象是否存活，取消后对象仍可能存活。
- cancel 立即取走闭包，已入轮的空引用按原期限退出。一次入轮占一个位置，频繁续期会增加尚未过期的位置数。
- 单次定时器持有轮的弱引用。轮关闭后，即使外部稍后释放强引用，也不会启动该闭包。普通 ReferenceWheel 只释放对象，业务对象自己的 Drop 仍按 Rust 规则执行。
- 闭包同步运行在最后释放引用的线程上。应保持简短、避免 panic。持锁的调用方用 collect_elapsed 收集引用，解锁后再释放。

### 周期任务

任务表持有长期存在的 `Arc<Recurring>`。每次排期的核心操作是 `self.schedule_at(tick, tag, Arc::clone(entry))`。tag 包含本次 Occurrence，默认内联存储。

1. 到期时 Placement::expire 把桶持有的 Arc 转入本次记录的 OnceLock。取消或替换尚未到期的记录时，这个位置仍为空，析构不会触发任务。
2. Scheduler::tick 释放调度器锁后清空到期列表。Occurrence::drop 升级指向调度器的 Weak，调用 on_period。使用弱引用避免任务和调度器互相保活，锁外析构避免重入死锁。
3. on_period 核对本次令牌。如果任务已经排队或正在执行，记录 skipped，否则加入 FIFO。两种情况都以当前调度时间安排下一次。长时间休眠后不会补跑每个错过的周期。
4. 有并发名额才派发业务闭包。Runner 保存 worker 与 Run 的对应关系。finish 核对执行令牌，归还名额，再写入结果。

watch_task 观察跨周期的任务对象。watch 只观察当前这一轮，首次调用才将内联记录提升为独立 Arc。持有后者的强引用会推迟本次排队和续期。调度台读取快照不需要升级这两种句柄。

## 线上改配置和异常情况

| 情况 | 处理与原因 |
|---|---|
| 修改刻度或槽数 | 保留绝对截止时间和本次记录，按新刻度重新放置。旧几何的历史不能套在新轮上 |
| 修改任务策略或暂停 | 解除旧排期，更新策略版本。旧执行结果不能用过时的重试延迟覆盖新策略 |
| 删除或重新登录实例 | 清除旧排期和排队项。正在执行的旧任务保留名额，完成后不能把结果写给同名新任务 |
| 队列与任务表发生变化 | 单张有序表管理注册任务，FIFO 保存稳定的任务引用。删除行不需要重编号排队项或重绑执行令牌 |
| worker 失败 | 执行器回收令牌并上报失败。已经排好的常规周期仍有效 |
| 网关重启 | 恢复配置并重新建立排期。游标、内存队列和最近 128 条事件属于本次进程 |

## 调度台上如何辨认任务

默认会话清理为 60 秒加 0～5 秒，额度预热首次尽快运行，随后为 300 秒加 0～30 秒。[自动升级](../crates/liftgate-core/src/auto_update.rs)继承升级器周期，默认 1800 秒加 0～30 秒。首次空闲检查默认 45 秒，忙碌重试默认 60 秒，两者也会加随机延迟。

- cascade 只表示物理下移。简单轮盘显示逻辑槽，3D 视图显示真实层和桶。
- queued 表示到期排队。scheduled 紧随其后通常是下一轮入轮。running 才表示已派发。
- 自动升级仍要求零活跃会话。deferred_busy 记录暂缓原因，retry 替换先前的常规排期，暂缓不增加完成数。实际升级以逐目标结果为准。
- 例如 69 秒可以来自 60 秒的忙碌重试加 9 秒随机延迟。应看首次、常规或重试标签，不能仅凭间隔推断升级已发生。

## 怎样接入新的后台任务

只需要延迟执行一次时，直接使用 after。要让任务出现在调度台，并共享并发限额和历史时，沿现有的会话清理入口接入。

1. 给任务组增加默认 Policy。load 会校验组名集合，为旧 scheduler.json 补上新组默认值，否则旧配置会被判为无效。
2. 在 specs 中列出任务的稳定名称、组名和 revision。影响业务对象的变更应反映到 revision。首次尽快执行用 Some(0)，按完整周期等待用 None。
3. 在 scheduler::run 中调用 Runner::register。闭包接收 Invocation，返回产出 Completion 的 future。它只描述一次执行。调度器负责下一次入轮。

下面是现有清理任务的注册代码。

```rust,ignore
let cleanup_state = state.clone();
runner.register(CLEAN, move |_| {
    cleanup(&cleanup_state);
    std::future::ready("ok".into())
});
```

4. 有外部进程或网络访问时，给业务调用设置截止时间和取消路径。有副作用的任务在执行前重查业务条件。暂缓时返回 retry_secs 和可公开的原因。避免把凭证或 CLI 原始输出写入事件。
5. 检查调度台对新组和状态的显示。用注入时钟验证首次排期、跳过、重试及运行中删除。时间轮算法无需修改。

## 低层接口变更

相对提交 `9d25d99`，Ticket 只标识一次入轮，不再携带对象的 Weak。直接使用底层凭据的调用方可以在入轮前用 `Arc::downgrade(&entry)` 观察对象，用 `remove(&ticket)` 取回元数据与强引用。上层的 after、renew、cancel 和 insert 用法保持不变。

## 验证与成本

```sh
cargo test --locked -p liftgate-scheduler documented_route_1392
cargo test --locked -p liftgate-timing-wheel -p liftgate-scheduler -p liftgate-task-runner
cargo bench --locked -p liftgate-scheduler --bench wheel --features bench-alloc
```

第一项验证桶、排期和事件顺序。完整测试覆盖非整刻度注册、跨轮误用、外部持有、关闭、实时配置、旧执行结果和暂停。分配基准区分首次注册与容量预热后的重复操作。范围和数据见[性能与内存](timing-wheel-benchmarks.md)。
