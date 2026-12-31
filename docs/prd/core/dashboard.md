# Dashboard

## 概述与范围

Realm Admin 登录管理后台后在本 Realm 的 Dashboard 查看运营概览，首屏自上而下为：

- 3 张用户指标卡片：总用户数、最近 7 天新增用户数、最近 7 天活跃用户数
- 认证趋势图：最近 30 天按天聚合的登录成功/失败次数
- 最近动态分区：最近用户、最近审计事件、最近积分动态三张表，按查看者权限分区显示（积分表另受积分功能开关门控）
- 新手任务清单卡片（卖点导向的核心能力入口与功能漫游重看入口，常驻呈现；清单条目与引导触发、完成态规则见 `docs/prd/core/realm-onboarding-guidance.md`）

管理导航统一由侧边栏承载。

范围外：自定义时间范围选择器（首版固定 7 天/30 天窗口）、实时推送/WebSocket、Roles/Permissions/Client Apps 计数统计、数据导出、指标告警/阈值通知、用户侧 Dashboard。

前提依赖：指标隔离依赖 Realm 体系；认证趋势以审计事件为数据源；访问控制依赖 RBAC 权限检查；Realm 创建完成后即可访问其 Dashboard。

## 业务规则与状态

- 所有指标严格按当前 Realm 隔离，不跨 Realm 泄露数据
- 指标卡片展示固定时间窗口：新增用户（7 天）、活跃用户（7 天）、认证趋势（30 天）；认证趋势数据缺失日期自动补零，保证完整 30 天数据
- **用户数口径**：总用户数与新增用户数按该 Realm 全部账户行计数，不按状态过滤——待验证与已注销（匿名化终态）账户同样计入；活跃用户数按最近 7 天内登录成功（审计登录事件）的独立用户计数。运营侧应知悉卡片数值是「账户行数」而非「可登录用户数」
- 认证趋势复用审计模块已有事件记录，不引入新的记录口径
- Dashboard 数据在页面加载时一次性拉取，不做实时刷新
- 访问控制：持 `dashboard.view` 权限方可进入 Dashboard（Realm Admin 角色默认包含）；持其他管理权限但缺此权限的用户不落 Dashboard 首页，按管理侧栏顺序重定向到其首个可见管理分区（与「登录后路由按权限而非角色」口径一致，见 `docs/prd/core/users.md`「业务规则与状态」）
- 状态表现：新 Realm 无数据时指标卡片显示 0、趋势图显示「暂无数据」；数据加载期间 Skeleton 占位；加载失败使用现有错误处理模式

## 功能与验收

- Realm Admin 登录后进入 Dashboard，首屏可见 3 张指标卡片和趋势图
- 所有指标严格按当前 Realm 隔离
- 最近动态分区按权限正确显示：持对应权限（`users.view` / `audit.view` / `points.view`）可见，缺失则该分区隐藏
- 新 Realm 的 Dashboard 不报错，显示空态
- "Total Users" 卡片可点击跳转用户管理页

## 参考资料

- 用户故事：US-RA-010、US-RA-011、US-RA-012（`docs/user-stories/core/realm-admin.md`）
- 相关 PRD：`docs/prd/core/audit.md`（审计日志，Dashboard 聚合其数据）、`docs/prd/core/users.md`、`docs/prd/core/realm-onboarding-guidance.md`
