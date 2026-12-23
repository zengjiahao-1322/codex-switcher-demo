# Codex Switcher 0.1.7 测试版 7 候选

0.1.7 测试版 7 候选：修复用量页因会话文件原地改写报错打不开、Windows 桌面端运行中切换被预检查误拦，以及 macOS 切换不同灰度账号时重复下载桌面运行环境的问题。测试版，可能有问题。

- 修复：用量页增量扫描改为校验上次游标前的尾部摘要，会话文件被原地改写且文件创建时间未变时自动从头重扫，不再报错 `expected value at line 1 column 1` 导致整页打不开。
- 修复：Windows 下 Codex 桌面端通过中间子进程启动 `codex.exe` 时，正确关联到根进程并去重；读取进程环境变量改为按实际 `EnvironmentSize` 限量读取，减少误报 `process_memory_unavailable`；重启桌面端时按桌面壳路径确认恢复。
- 改进：切换被桌面端预检查拦下时，在诊断日志里写入 `switch.rejected` 脱敏记录，并在提示中说明可先完全退出桌面端后再切换。
- 改进：在 macOS 及非 MSIX 环境下，切换来源后按账号自动保留并原子切换 `~/.cache/codex-runtimes/codex-primary-runtime` 缓存，避免不同灰度账号之间来回切换时反复重新下载约 290 MB 运行环境；Windows MSIX 模式不受影响。不保留数据的卸载及 `--cli cleanup` 会清理切换器自己的缓存目录。
- 刷新内置 OpenRouter 价格快照。

已知问题：
- 手动运行卸载脚本或在 Mac 上用脚本卸载时，不会还原侧边栏规则。
- 用量统计看不到首字延迟、TPS，也看不到网关内部用的是哪个号，这些请在网关自己的面板里看。
- 远程功能仍未在真实的 Remote-SSH Linux 服务器上验收；macOS 版没有实机测试。
