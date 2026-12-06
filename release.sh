#!/bin/bash

set -e

# 配置
get_remote_info() {
    local remote_info
    remote_info=$(git remote -v 2>/dev/null | head -1)
    if [ -z "$remote_info" ]; then
        return 1
    fi
    # 提取仓库路径，支持 origin 等名称
    echo "$remote_info" | sed -E 's/.*github\.com[:/]([^.]+).*/\1/' | awk '{print $1}'
}

# 支持环境变量覆盖（测试注入点）；默认从 git remote 自动提取
REPO_NAME="${RELEASE_REPO_NAME:-$(get_remote_info || echo "SwallowP2p")}"

# 版本号权威来源：workspace Cargo.toml（CHANGELOG 版本策略与之一致）
get_workspace_version() {
    grep -m1 '^version' "$(dirname "${BASH_SOURCE[0]}")/Cargo.toml" 2>/dev/null | \
        sed -E 's/.*"([^"]+)".*/\1/' || echo "0.1.0"
}

# 颜色输出
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m' # No Color

echo_info() {
    echo -e "${BLUE}[INFO]${NC} $1"
}

echo_success() {
    echo -e "${GREEN}[SUCCESS]${NC} $1"
}

echo_error() {
    echo -e "${RED}[ERROR]${NC} $1"
}

echo_warning() {
    echo -e "${YELLOW}[WARNING]${NC} $1"
}

# 检查 Git 状态
check_git_status() {
    if ! git rev-parse --git-dir > /dev/null 2>&1; then
        echo_error "当前目录不是 Git 仓库"
        exit 1
    fi
}

# 获取最新版本号
get_latest_release() {
    curl -s "https://api.github.com/repos/$REPO_NAME/releases/latest" 2>/dev/null | \
        grep '"tag_name"' | sed -E 's/.*"([^"]+)".*/\1/' || echo ""
}

# 获取当前 git 版本
get_current_version() {
    # 获取本地最新正式 tag（过滤 -beta 测试版 tag——version:refname 排序会把
    # v0.1.3-beta.3 排在 v0.1.3 之前，导致正式发布推荐版本号被测试版干扰）
    git tag --sort=-version:refname 2>/dev/null | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | head -1 || echo "v0.0.0"
}

# 提交并推送代码
push_to_github() {
    echo ""
    echo "=== 提交代码到 GitHub ==="
    echo ""

    # 检查远程仓库
    remote_name=$(git remote 2>/dev/null | head -1)
    if [ -z "$remote_name" ]; then
        echo_error "未找到远程仓库"
        exit 1
    fi
    echo_info "检测到远程仓库: $remote_name"

    # 检查分支
    current_branch=$(git branch --show-current)
    if [ "$current_branch" != "main" ]; then
        echo_warning "当前不在 main 分支 (当前: $current_branch)"
        read -p "是否切换到 main 分支? (y/n): " confirm
        if [ "$confirm" = "y" ] || [ "$confirm" = "Y" ]; then
            if ! git show-ref --verify --quiet refs/heads/main; then
                echo_error "本地不存在 main 分支，无法切换"
                return 1
            fi
            if ! git checkout main; then
                echo_error "切换到 main 分支失败"
                return 1
            fi
            # 远程 main 由服务端合并更新，本地 main 通常落后 → 先同步，
            # 否则随后的 push 必然 non-ff 被拒
            echo_info "同步本地 main 到远程 main..."
            if ! git pull --ff-only "$remote_name" main; then
                echo_error "本地 main 与远程 main 已分叉，无法 fast-forward 同步，请手动处理"
                return 1
            fi
        else
            echo_info "继续在当前分支操作"
        fi
    fi
    current_branch=$(git branch --show-current)

    # 拉取远程最新引用（ahead/behind 判定与推送检测都依赖新鲜 tracking）
    echo_info "拉取远程最新代码..."
    if ! git fetch "$remote_name" --prune; then
        echo_error "git fetch 失败，请检查网络连接"
        return 1
    fi

    # 显示更改
    echo ""
    echo_info "当前更改:"
    git status --short

    # 用 porcelain 判定（覆盖 untracked/staged/modified；diff-index 会无视新建文件）
    echo ""
    if [ -z "$(git status --porcelain 2>/dev/null)" ]; then
        # 无新更改：若本地仍领先远程（如上次推送失败遗留的提交）则补推；
        # push 同时天然检测远程领先（non-ff 被拒 → 明确报错提示 pull）
        ahead=$(git rev-list --count "refs/remotes/$remote_name/$current_branch..$current_branch" 2>/dev/null || echo 0)
        if [ "$ahead" -gt 0 ]; then
            echo_info "工作区无新更改，但本地有 $ahead 个未推送提交，执行推送..."
        fi
        if ! git push "$remote_name" "$current_branch"; then
            echo_error "推送失败（远程包含本地没有的提交），请先执行 git pull 同步"
            return 1
        fi
        if [ "$ahead" -gt 0 ]; then
            echo_success "代码已成功推送到 GitHub!"
        else
            echo_info "没有需要提交的更改，本地与远程已同步"
        fi
        return 0
    fi

    echo ""
    read -p "输入提交信息 (留空使用默认): " commit_msg
    if [ -z "$commit_msg" ]; then
        commit_msg="Update: $(date '+%Y-%m-%d %H:%M:%S')"
    fi

    echo ""
    echo_info "执行: git add . && git commit -m '$commit_msg'"
    git add .
    if ! git commit -m "$commit_msg"; then
        echo_error "git commit 失败（可能是 pre-commit hook 拒绝或配置问题）"
        return 1
    fi

    echo ""
    echo_info "推送到 $remote_name/$current_branch..."
    if ! git push "$remote_name" "$current_branch"; then
        echo_error "推送失败（远程可能包含本地没有的提交），请先执行 git pull"
        return 1
    fi

    echo_success "代码已成功推送到 GitHub!"
}

# 发布版本
create_release() {
    echo ""
    echo "=== 创建新版本 ==="
    echo ""

    # 获取远程仓库名称
    remote_name=$(git remote 2>/dev/null | head -1)
    if [ -z "$remote_name" ]; then
        echo_error "未找到远程仓库"
        exit 1
    fi
    echo_info "检测到远程仓库: $remote_name"

    # 正式版只针对 main 分支（写死：非 main 直接拒绝，不提供交互切换；
    # beta 等分支发布测试版请用菜单 8）
    current_branch=$(git branch --show-current)
    if [ "$current_branch" != "main" ]; then
        echo_error "操作 2 仅支持 main 分支发布正式版（当前: $current_branch）——测试版请用菜单 8"
        return 1
    fi

    # 远程 main 由服务端合并更新，本地 main 通常落后 → 打 tag 前先同步
    echo_info "同步本地 main 到远程 main..."
    if ! git pull --ff-only "$remote_name" main; then
        echo_error "本地 main 与远程 main 已分叉，无法 fast-forward 同步，请手动处理"
        return 1
    fi

    # 获取当前版本
    current_version=$(get_current_version)
    echo_info "当前版本: $current_version"

    # 获取提交次数（本地 HEAD 为准；GitHub API 仅作参考展示）
    commit_count=$(git rev-list --count HEAD 2>/dev/null || echo "0")
    echo_info "提交次数: $commit_count"

    # 生成推荐版本号：有 tag 时基于最新 tag 递增 patch；
    # 无 tag 时取 workspace Cargo.toml 版本（版本权威来源，v0.1.0 起）
    if [[ "$current_version" =~ ^v([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
        major="${BASH_REMATCH[1]}"
        minor="${BASH_REMATCH[2]}"
        patch="${BASH_REMATCH[3]}"
        recommended_version="v${major}.${minor}.$((patch + 1))"
    else
        workspace_version=$(get_workspace_version)
        if [[ "$workspace_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
            recommended_version="v${workspace_version}"
        else
            recommended_version="v0.1.0"
        fi
    fi

    echo ""
    echo_info "推荐版本号: $recommended_version"
    echo ""
    read -p "输入新版本号 (留空使用推荐版本号 $recommended_version): " new_version

    # 如果用户直接回车，使用推荐版本号
    if [ -z "$new_version" ]; then
        new_version="$recommended_version"
    else
        # 验证版本格式并添加 v 前缀
        if [[ "$new_version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
            new_version="v$new_version"
        elif ! [[ "$new_version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
            echo_error "版本号格式错误，请使用 *.*.* 格式"
            exit 1
        fi
    fi

    echo_info "创建版本: $new_version"

    # 检查版本是否已存在
    if git tag | grep -q "^${new_version}$"; then
        echo_warning "版本 $new_version 已存在"
        read -p "是否删除旧 tag 并重新发布? (y/n): " confirm
        if [ "$confirm" = "y" ] || [ "$confirm" = "Y" ]; then
            git tag -d "$new_version" 2>/dev/null && echo_info "已删除本地 tag: $new_version"
            git push "$remote_name" --delete "$new_version" 2>/dev/null && echo_info "已删除远程 tag: $new_version" || echo_warning "远程 tag 可能不存在"
        else
            echo_info "已取消发布"
            return
        fi
    fi

    echo ""
    echo_info "创建 tag: $new_version"
    git tag "$new_version"

    echo ""
    echo_info "推送 tag 到 GitHub..."
    git push "$remote_name" "$new_version"

    echo_success "已创建版本 $new_version 并推送!"
    echo ""
    echo_info "tag 推送完成后，若仓库已配置 GitHub Actions 将自动开始构建各平台产物"
    echo_info "查看构建进度: https://github.com/$REPO_NAME/actions"
}

# 发布测试版：基于指定分支（默认 beta）打 v{版本}-beta.N tag 触发构建
# 产物在 GitHub Release 上标记为 Pre-release + 标题"测试版"；main 分支正式 tag 才是正式版
create_beta_release() {
    echo ""
    echo "=== 发布测试版（指定分支） ==="
    echo ""

    # 获取远程仓库名称
    remote_name=$(git remote 2>/dev/null | head -1)
    if [ -z "$remote_name" ]; then
        echo_error "未找到远程仓库"
        return 1
    fi
    echo_info "检测到远程仓库: $remote_name"

    # 分支选择（默认 beta）
    read -p "输入发布分支 (留空使用 beta): " branch
    if [ -z "$branch" ]; then
        branch="beta"
    fi
    if ! git show-ref --verify --quiet "refs/heads/$branch"; then
        echo_error "本地未找到分支: $branch"
        return 1
    fi

    # 拉取远程最新引用；本地与远程分支不一致则拒绝发布（tag 必须基于已推送内容）
    echo_info "拉取远程最新代码..."
    if ! git fetch "$remote_name" --prune; then
        echo_error "git fetch 失败，请检查网络连接"
        return 1
    fi
    if git rev-parse --verify -q "refs/remotes/$remote_name/$branch" >/dev/null; then
        local_head=$(git rev-parse "$branch")
        remote_head=$(git rev-parse "refs/remotes/$remote_name/$branch")
        if [ "$local_head" != "$remote_head" ]; then
            echo_error "本地 $branch ($local_head) 与远程 ($remote_head) 不一致，请先同步 (git pull / git push) 后再发布"
            return 1
        fi
    else
        echo_warning "远程不存在分支 $branch，将基于本地 $branch 发布"
    fi

    # 版本号来源：该分支可到达的最新正式 tag（v*.*.*，过滤 -beta 预发布 tag）；
    # 无正式 tag 时回退 workspace Cargo.toml 版本（与正式发布口径一致）
    base_tag=$(git tag --merged "$branch" --sort=-version:refname 2>/dev/null | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | head -1)
    if [ -n "$base_tag" ]; then
        base_version="${base_tag#v}"
    else
        base_version=$(get_workspace_version)
        echo_warning "分支 $branch 无正式版本 tag，回退 workspace 版本: $base_version"
    fi

    # 推荐 tag：同版本前缀下已存在的最大 beta 序号 + 1
    max_n=$(git tag --list "v${base_version}-beta.*" 2>/dev/null | sed -E 's/.*-beta\.([0-9]+)$/\1/' | sort -n | tail -1)
    if [ -z "$max_n" ]; then
        max_n=0
    fi
    recommended_tag="v${base_version}-beta.$((max_n + 1))"

    echo ""
    echo_info "推荐测试版 tag: $recommended_tag"
    echo ""
    read -p "输入测试版 tag (留空使用推荐): " new_tag
    if [ -z "$new_tag" ]; then
        new_tag="$recommended_tag"
    fi

    # 格式校验（语义化预发布版本）
    if ! [[ "$new_tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+-beta\.[0-9]+$ ]]; then
        echo_error "tag 格式错误，请使用 v*.*.*-beta.N 格式 (如 v0.1.3-beta.1)"
        return 1
    fi

    # 本地/远程已存在检查（测试版不做删除重发，换新序号即可）
    if git tag | grep -q "^${new_tag}$"; then
        echo_error "本地已存在 tag: $new_tag，请换一个序号"
        return 1
    fi
    if git ls-remote --tags "$remote_name" "refs/tags/${new_tag}" | grep -q "refs/tags/${new_tag}$"; then
        echo_error "远程已存在 tag: $new_tag，请换一个序号"
        return 1
    fi

    tag_commit=$(git rev-parse --short "$branch")
    echo ""
    echo_info "将基于 $branch 的提交 $tag_commit 创建测试版 tag: $new_tag"
    read -p "确认发布? (y/n): " confirm
    if [ "$confirm" != "y" ] && [ "$confirm" != "Y" ]; then
        echo_info "已取消发布"
        return
    fi

    echo ""
    echo_info "创建 tag: $new_tag"
    git tag "$new_tag" "$branch"

    echo ""
    echo_info "推送测试版 tag 到 GitHub..."
    if ! git push "$remote_name" "$new_tag"; then
        echo_error "推送失败，本地 tag 已创建，可手动执行: git push $remote_name $new_tag"
        return 1
    fi

    echo_success "已创建测试版 $new_tag 并推送!"
    echo ""
    echo_info "GitHub Actions 将自动构建，产物将标记为测试版 (Pre-release)"
    echo_info "查看构建进度: https://github.com/$REPO_NAME/actions"
}

# 下载最新版本
download_latest() {
    echo ""
    echo "=== 下载最新版本 ==="
    echo ""

    # 获取最新版本信息
    echo_info "正在获取最新版本信息..."

    # 检查 GitHub CLI
    if command -v gh &> /dev/null && gh auth status &> /dev/null; then
        latest_info=$(gh release view --repo "$REPO_NAME" --json tagName,url 2>/dev/null || echo "")
        latest_version=$(echo "$latest_info" | grep -o '"tagName"[[:space:]]*:[[:space:]]*"[^"]*"' | cut -d'"' -f4)
    fi

    # 备用方案: 使用 API
    if [ -z "$latest_version" ]; then
        latest_version=$(get_latest_release)
    fi

    if [ -z "$latest_version" ]; then
        echo_error "无法获取最新版本，请检查仓库地址"
        exit 1
    fi

    echo_info "最新版本: $latest_version"

    # 获取可用的下载资产
    echo ""
    echo_info "可用下载包:"

    if command -v gh &> /dev/null && gh auth status &> /dev/null; then
        assets=$(gh release view "$latest_version" --repo "$REPO_NAME" --json assets -q '.assets[] | .name' 2>/dev/null || echo "")
        if [ -n "$assets" ]; then
            echo "$assets" | while read -r asset; do
                echo "  - $asset"
            done
        fi
    fi

    echo ""
    echo_info "下载链接: https://github.com/$REPO_NAME/releases/tag/$latest_version"

    # 选择下载类型（CLI = fabric 单二进制；FFI = C ABI 通用二进制资产，五端消费面）
    echo ""
    echo "选择下载类型:"
    echo "  1. CLI macOS Apple Silicon (aarch64)"
    echo "  2. CLI macOS Intel (x86_64)"
    echo "  3. CLI Linux x86_64"
    echo "  4. CLI Windows x86_64 (EXE)"
    echo "  5. FFI macOS universal (dylib+staticlib+fabric.h)"
    echo "  6. FFI Linux x86_64 (so+a+fabric.h)"
    echo "  7. FFI Windows x86_64 (dll+lib+fabric.h)"
    echo "  8. FFI Android (4 ABI so+a+fabric.h)"
    echo "  9. FFI iOS xcframework"
    read -p "请选择 (1-9): " download_type

    case $download_type in
        1)
            # CLI 资产 pattern 以 fabric-v 锚定，避免 gh test() 过滤误捞 fabric-ffi-* 资产
            asset_pattern="fabric-v*-aarch64-apple-darwin.zip"
            asset_file="fabric-${latest_version}-aarch64-apple-darwin.zip"
            asset_ext="zip"
            ;;
        2)
            asset_pattern="fabric-v*-x86_64-apple-darwin.zip"
            asset_file="fabric-${latest_version}-x86_64-apple-darwin.zip"
            asset_ext="zip"
            ;;
        3)
            asset_pattern="fabric-v*-x86_64-unknown-linux-gnu.zip"
            asset_file="fabric-${latest_version}-x86_64-unknown-linux-gnu.zip"
            asset_ext="zip"
            ;;
        4)
            asset_pattern="fabric-v*-x86_64-pc-windows-gnu.exe"
            asset_file="fabric-${latest_version}-x86_64-pc-windows-gnu.exe"
            asset_ext="exe"
            ;;
        5)
            asset_pattern="fabric-ffi-*-universal-apple-darwin.zip"
            asset_file="fabric-ffi-${latest_version}-universal-apple-darwin.zip"
            asset_ext="zip"
            ;;
        6)
            asset_pattern="fabric-ffi-*-x86_64-unknown-linux-gnu.zip"
            asset_file="fabric-ffi-${latest_version}-x86_64-unknown-linux-gnu.zip"
            asset_ext="zip"
            ;;
        7)
            asset_pattern="fabric-ffi-*-x86_64-pc-windows-gnu.zip"
            asset_file="fabric-ffi-${latest_version}-x86_64-pc-windows-gnu.zip"
            asset_ext="zip"
            ;;
        8)
            asset_pattern="fabric-ffi-*-android.zip"
            asset_file="fabric-ffi-${latest_version}-android.zip"
            asset_ext="zip"
            ;;
        9)
            asset_pattern="fabric-ffi-*-ios.xcframework.zip"
            asset_file="fabric-ffi-${latest_version}-ios.xcframework.zip"
            asset_ext="zip"
            ;;
        *)
            echo_error "无效选择"
            exit 1
            ;;
    esac

    echo ""
    read -p "确认下载? (y/n): " confirm
    if [ "$confirm" != "y" ] && [ "$confirm" != "Y" ]; then
        echo_info "已取消"
        return
    fi

    cd ~/Downloads
    echo_info "开始下载..."

    download_url=""
    if command -v gh &> /dev/null && gh auth status &> /dev/null; then
        download_url=$(gh release view "$latest_version" --repo "$REPO_NAME" --json assets -q ".assets[] | select(.name | test(\"$asset_pattern\")) | .url" 2>/dev/null || echo "")
    fi

    if [ -z "$download_url" ]; then
        # fallback 用确定资产名（asset_pattern 的 * 仅用于 gh 的 test() 过滤，进 URL 会 404）
        download_url="https://github.com/$REPO_NAME/releases/download/${latest_version}/${asset_file}"
    fi

    # 下载文件名与资产名一致（CLI 与 FFI 同下载目录互不覆盖）
    if command -v curl &> /dev/null; then
        curl -L -o "${asset_file}" "$download_url" 2>&1
    elif command -v wget &> /dev/null; then
        wget -O "${asset_file}" "$download_url"
    fi

    echo_success "下载完成!"
}

# 清除 GitHub Actions
clean_actions() {
    echo ""
    echo "=== 清除 GitHub Actions ==="
    echo ""
    echo "  1. 清除失败的 Actions"
    echo "  2. 清除所有 Actions"
    echo "  0. 返回"
    echo ""
    read -p "请选择: " sub_choice

    case $sub_choice in
        1)
            clean_failed_actions
            ;;
        2)
            clean_all_actions
            ;;
        0)
            return
            ;;
        *)
            echo_error "无效选择"
            ;;
    esac
}

# 清除失败的 GitHub Actions
clean_failed_actions() {
    echo ""
    echo "=== 清除失败的 GitHub Actions ==="
    echo ""

    if ! command -v gh &> /dev/null; then
        echo_error "需要安装 GitHub CLI"
        echo "安装命令: brew install gh"
        exit 1
    fi

    if ! gh auth status &> /dev/null; then
        echo_error "未登录 GitHub"
        echo "请运行: gh auth login"
        exit 1
    fi

    echo_info "获取失败的 Actions 运行..."

    failed_runs=$(gh run list --repo "$REPO_NAME" --status failure --json databaseId,workflowName --jq '.[] | "\(.databaseId) \(.workflowName)"' 2>/dev/null)

    if [ -z "$failed_runs" ]; then
        echo_info "没有失败的 Actions 运行"
        return
    fi

    echo ""
    echo_info "找到以下失败的运行:"
    echo "$failed_runs" | while read -r id name; do
        echo "  - [$id] $name"
    done

    echo ""
    read -p "确认删除所有失败运行? (y/n): " confirm
    if [ "$confirm" = "y" ] || [ "$confirm" = "Y" ]; then
        echo ""
        echo_info "正在删除..."
        echo "$failed_runs" | while read -r id name; do
            gh run delete "$id" --repo "$REPO_NAME" 2>/dev/null && echo_success "已删除: $name ($id)" || echo_error "删除失败: $id"
        done
        echo_success "清理完成!"
    else
        echo_info "已取消"
    fi
}

# 清除所有 GitHub Actions
clean_all_actions() {
    echo ""
    echo "=== 清除所有 GitHub Actions ==="
    echo ""

    if ! command -v gh &> /dev/null; then
        echo_error "需要安装 GitHub CLI"
        echo "安装命令: brew install gh"
        exit 1
    fi

    if ! gh auth status &> /dev/null; then
        echo_error "未登录 GitHub"
        echo "请运行: gh auth login"
        exit 1
    fi

    echo_warning "此操作将删除所有 Actions 运行记录！"
    echo ""
    read -p "确认删除所有 Actions? (y/n): " confirm
    if [ "$confirm" != "y" ] && [ "$confirm" != "Y" ]; then
        echo_info "已取消"
        return
    fi

    echo ""
    echo_info "获取所有 Actions 运行..."

    all_runs=$(gh run list --repo "$REPO_NAME" --json databaseId --jq '.[] | .databaseId' 2>/dev/null)

    if [ -z "$all_runs" ]; then
        echo_info "没有 Actions 运行"
        return
    fi

    echo_info "正在删除..."
    deleted=0
    failed=0
    for id in $all_runs; do
        if gh run delete "$id" --repo "$REPO_NAME" 2>/dev/null; then
            ((deleted++)) || true
        else
            ((failed++)) || true
        fi
    done
    echo_success "已删除: $deleted 个, 失败: $failed 个"
}

# 删除 tag
delete_tag() {
    echo ""
    echo "=== 删除 Tag ==="
    echo ""
    echo "  1. 删除指定 Tag"
    echo "  2. 删除所有 Tags"
    echo "  0. 返回"
    echo ""
    read -p "请选择: " sub_choice

    case $sub_choice in
        1)
            delete_single_tag
            ;;
        2)
            delete_all_tags
            ;;
        0)
            return
            ;;
        *)
            echo_error "无效选择"
            ;;
    esac
}

# 删除指定 tag
delete_single_tag() {
    echo ""
    echo "=== 删除指定 Tag ==="
    echo ""

    remote_name=$(git remote 2>/dev/null | head -1)
    if [ -z "$remote_name" ]; then
        echo_error "未找到远程仓库"
        exit 1
    fi

    echo_info "本地 Tags:"
    git tag --sort=-version:refname | head -10

    echo ""
    read -p "输入要删除的 tag 名称 (如 v0.1.0): " tag_name

    if [ -z "$tag_name" ]; then
        echo_error "请输入 tag 名称"
        exit 1
    fi

    if ! git tag | grep -q "^${tag_name}$"; then
        echo_error "本地未找到 tag: $tag_name"
        exit 1
    fi

    echo ""
    read -p "确认删除本地 tag '$tag_name'? (y/n): " confirm
    if [ "$confirm" = "y" ] || [ "$confirm" = "Y" ]; then
        git tag -d "$tag_name"
        echo_success "已删除本地 tag: $tag_name"
    fi

    echo ""
    read -p "同时删除远程 tag '$tag_name'? (y/n): " confirm
    if [ "$confirm" = "y" ] || [ "$confirm" = "Y" ]; then
        git push "$remote_name" --delete "$tag_name" 2>/dev/null && echo_success "已删除远程 tag: $tag_name" || echo_warning "远程 tag 可能不存在"
    fi
}

# 删除所有 tags
delete_all_tags() {
    echo ""
    echo "=== 删除所有 Tags ==="
    echo ""

    remote_name=$(git remote 2>/dev/null | head -1)
    if [ -z "$remote_name" ]; then
        echo_error "未找到远程仓库"
        exit 1
    fi

    local_tags=$(git tag --sort=-version:refname 2>/dev/null)
    if [ -z "$local_tags" ]; then
        echo_info "没有本地 Tags"
        return
    fi

    echo_info "本地 Tags:"
    echo "$local_tags" | head -10
    echo ""

    echo_warning "此操作将删除所有本地和远程 Tags！"
    echo ""
    read -p "确认删除所有 Tags? (y/n): " confirm
    if [ "$confirm" != "y" ] && [ "$confirm" != "Y" ]; then
        echo_info "已取消"
        return
    fi

    echo ""
    echo_info "正在删除本地 Tags..."
    deleted_local=0
    for tag in $local_tags; do
        if git tag -d "$tag" 2>/dev/null; then
            ((deleted_local++)) || true
        fi
    done
    echo_success "已删除本地 Tags: $deleted_local 个"

    echo_info "正在删除远程 Tags..."
    deleted_remote=0
    failed_remote=0
    for tag in $local_tags; do
        if git push "$remote_name" --delete "$tag" 2>/dev/null; then
            ((deleted_remote++)) || true
        else
            ((failed_remote++)) || true
        fi
    done
    echo_success "已删除远程 Tags: $deleted_remote 个, 失败: $failed_remote 个"
}

# 重新触发最新版本的 GitHub Actions
rerun_latest_action() {
    echo ""
    echo "=== 重新触发最新版本的 GitHub Actions ==="
    echo ""

    # 检查 GitHub CLI
    if ! command -v gh &> /dev/null; then
        echo_error "需要安装 GitHub CLI"
        echo "安装命令: brew install gh"
        exit 1
    fi

    # 检查登录状态
    if ! gh auth status &> /dev/null; then
        echo_error "未登录 GitHub"
        echo "请运行: gh auth login"
        exit 1
    fi

    # 获取远程仓库名称
    remote_name=$(git remote 2>/dev/null | head -1)
    if [ -z "$remote_name" ]; then
        echo_error "未找到远程仓库"
        exit 1
    fi
    echo_info "检测到远程仓库: $remote_name"

    # 获取最新 tag
    echo_info "获取最新版本 tag..."
    latest_tag=$(git tag --sort=-version:refname 2>/dev/null | head -1)

    if [ -z "$latest_tag" ]; then
        echo_error "未找到任何 tag"
        exit 1
    fi

    echo_info "最新版本: $latest_tag"
    echo ""
    read -p "确认重新触发 $latest_tag 的构建? (y/n): " confirm

    if [ "$confirm" != "y" ] && [ "$confirm" != "Y" ]; then
        echo_info "已取消"
        return
    fi

    # 删除并重新推送 tag
    echo ""
    echo_info "删除远程 tag..."
    git push "$remote_name" --delete "$latest_tag" 2>/dev/null || echo_warning "远程 tag 可能不存在"

    echo_info "重新推送 tag: $latest_tag"
    git push "$remote_name" "$latest_tag"

    echo_success "已重新触发 GitHub Actions!"
    echo_info "查看构建进度: https://github.com/$REPO_NAME/actions"
}

# 将本地 beta 分支远程推送到 main（全程不检出 main，本地只保留 beta 分支）
#
# 合并策略（按序判定）:
#   1. 远程 main 不存在            → 直接推送 beta 首建 main
#   2. beta 是远程 main 的祖先     → 无新内容，明确提示（不假成功）
#   3. 远程 main 是 beta 的祖先    → fast-forward 推送（零 merge commit，最常见路径）
#   4. 分叉                        → GitHub API merge；成功后把含 merge commit 的
#                                    main 回写到远程 beta（消除分叉，下次回到 ff 路径）
merge_beta_to_main() {
    echo ""
    echo "=== 推送 beta 内容到远程 main 分支 ==="
    echo ""

    # 检查远程仓库
    remote_name=$(git remote 2>/dev/null | head -1)
    if [ -z "$remote_name" ]; then
        echo_error "未找到远程仓库"
        return 1
    fi

    # 校验本地 beta 分支存在
    if ! git show-ref --verify --quiet refs/heads/beta; then
        echo_error "本地未找到 beta 分支"
        return 1
    fi

    # 工作区必须干净，确保推送内容与本地提交状态一致
    if [ -n "$(git status --porcelain 2>/dev/null)" ]; then
        echo_error "工作区有未提交的更改，请先提交或暂存 (git stash)"
        git status --short
        return 1
    fi

    # 拉取远程最新引用
    echo_info "拉取远程最新代码..."
    if ! git fetch "$remote_name" --prune; then
        echo_error "git fetch 失败"
        return 1
    fi

    # 场景 1: 远程 main 尚不存在 → 推送 beta 首建 main
    if ! git rev-parse --verify -q "refs/remotes/$remote_name/main" >/dev/null; then
        echo_info "远程 main 不存在，推送 beta 首建..."
        if git push "$remote_name" beta:main; then
            echo_success "远程 main 已创建并同步到 beta!"
            return 0
        fi
        echo_error "推送 main 失败，请检查远程仓库权限"
        return 1
    fi

    # 场景 2: beta 已被远程 main 包含 → 无新内容（merges API 对此返回 409，
    # 旧实现回退推送 Everything-up-to-date 后仍显示成功，造成「假成功」）
    if git merge-base --is-ancestor beta "refs/remotes/$remote_name/main"; then
        echo_info "远程 main 已包含 beta 全部提交，无需合并"
        return 0
    fi

    # 场景 3: fast-forward 可行（远程 main 是 beta 的祖先）→ 直接推送
    if git merge-base --is-ancestor "refs/remotes/$remote_name/main" beta; then
        echo_info "远程 main 落后于 beta，fast-forward 推送..."
        if git push "$remote_name" beta:main; then
            echo_success "远程 main 已同步到 beta!"
            return 0
        fi
        echo_error "fast-forward 推送失败，请检查远程仓库权限"
        return 1
    fi

    # 场景 4: 真分叉 → GitHub API 服务端合并
    if command -v gh &> /dev/null && gh auth status &> /dev/null && [[ "$REPO_NAME" == */* ]]; then
        # 先同步远程 beta，保证服务端合并包含本地最新内容
        echo_info "同步本地 beta 到远程 beta..."
        if ! git push "$remote_name" beta; then
            echo_error "推送 beta 失败（远程 beta 可能包含本地没有的提交），请先执行 git pull 同步 beta 分支"
            return 1
        fi
        echo_info "分支已分叉，调用 GitHub API 远程合并 beta -> main..."
        if merge_output=$(gh api -X POST "repos/$REPO_NAME/merges" -f base=main -f head=beta 2>&1); then
            echo_success "GitHub API 远程合并完成: beta 已合并到 main!"
            return 0
        fi
        if echo "$merge_output" | grep -qi "conflict"; then
            echo_error "远程合并存在冲突，无法自动完成，请在本地手动处理"
            return 1
        fi
        echo_error "GitHub API 合并失败: $merge_output"
        echo_info "分支已分叉且 API 合并失败，请手动处理（本地: git checkout main && git merge beta && git push && git checkout beta）"
        return 1
    fi

    echo_error "分支已分叉且未安装/登录 GitHub CLI，无法自动合并: brew install gh && gh auth login"
    return 1
}

# 构建 fabric-ffi 静态库并部署到 Swallowdesk 本地开发（vendor/ 静态链接）
# 仅本地开发测试用：调用 scripts/build-ffi.sh 产出当前平台 release 产物，
# 拷贝 libfabric_ffi.a + fabric.h 到上层 vendor/（build.rs 查找顺序 FABRIC_FFI_DIR → vendor/；
# dylib 无引用不拷——Swallowdesk 仅静态链接 .a）
build_ffi_for_swallowdesk() {
    echo ""
    echo "=== 构建 FFI 库并部署到 Swallowdesk 本地开发 ==="
    echo ""

    local root
    root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

    # Swallowdesk 路径：缺省同级兄弟目录，可用环境变量 SWALLOWDESK_DIR 覆盖
    local desk_dir="${SWALLOWDESK_DIR:-$root/../Swallowdesk}"
    if [ ! -d "$desk_dir/native/fabric_flutter" ]; then
        echo_error "未找到 Swallowdesk 绑定包目录: $desk_dir/native/fabric_flutter"
        echo_info "如路径不同，请设置环境变量 SWALLOWDESK_DIR 后重试"
        return 1
    fi

    echo_info "构建基座 fabric-ffi（当前平台 release，macOS 双架构 universal）..."
    if ! "$root/scripts/build-ffi.sh"; then
        echo_error "FFI 构建失败，请检查上方构建日志"
        return 1
    fi

    local vendor_dir="$desk_dir/native/fabric_flutter/vendor"
    echo_info "部署产物到 $vendor_dir ..."
    mkdir -p "$vendor_dir"
    cp "$root/dist/libfabric_ffi.a" "$vendor_dir/libfabric_ffi.a"
    cp "$root/dist/fabric.h" "$vendor_dir/fabric.h"

    echo_success "FFI 静态库已部署到 Swallowdesk vendor/!"
    echo_info "后续验证: cd $desk_dir && cargo check -p fabric_flutter"
}

# 本地编译 FFI 产物到 dist/（仅本地分发，不部署 Swallowdesk）：
# fabric.h + 平台二进制，口径与 GitHub release 的 fabric-ffi-* 资产一致，供其他项目下载/取用
build_ffi_local() {
    echo ""
    echo "=== 本地编译 FFI 产物 (dist/) ==="
    echo "  1. macOS universal（本机，dylib + .a）"
    echo "  2. Linux x86_64（交叉，.so + .a）"
    echo "  3. Windows x86_64（交叉，.dll + .a）"
    echo "  4. Android 4 ABI（交叉，.so + .a）"
    echo "  5. iOS xcframework（device + sim 双 slice）"
    echo "  0. 返回"
    read -p "请选择目标平台 (0-5): " pf

    local platform
    case $pf in
        1) platform=macos ;;
        2) platform=linux ;;
        3) platform=windows ;;
        4) platform=android ;;
        5) platform=ios ;;
        0) return 0 ;;
        *) echo_warning "无效选择，返回主菜单"; return 1 ;;
    esac

    local root
    root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

    echo_info "构建 fabric-ffi（$platform，依赖缺失的平台 build-ffi.sh 会自动跳过并提示）..."
    if ! "$root/scripts/build-ffi.sh" "$platform"; then
        echo_error "FFI 构建失败，请检查上方构建日志"
        return 1
    fi

    echo_success "FFI 产物已就绪（口径与 GitHub release 资产一致）："
    # macos/ios 产物落 dist/；linux/android/windows 落 target/<triple>/release/（build-ffi.sh 口径）
    ls -lh "$root/dist/fabric.h" "$root/dist"/libfabric_ffi* "$root/dist"/fabric_ffi* "$root/dist"/fabric-ffi.xcframework 2>/dev/null | awk '{print "  " $5 "\t" $9}'
    echo_info "linux/android/windows 交叉产物见 target/<triple>/release/（libfabric_ffi.so|a / fabric_ffi.dll）"
}

# 主菜单
show_menu() {
    echo ""
    echo "╔══════════════════════════════════════════════════╗"
    echo "║          PeerFabric 发布工具 v1.0               ║"
    echo "╠══════════════════════════════════════════════════╣"
    echo "║  1. 提交代码到 GitHub (main 分支)                ║"
    echo "║  2. 发布新版本 (创建 tag 触发 GitHub Actions)    ║"
    echo "║  3. 下载最新版本                                ║"
    echo "║  4. 清除 Actions                               ║"
    echo "║  5. 删除 Tag                                   ║"
    echo "║  6. 重新触发最新版本 GitHub Actions            ║"
    echo "║  7. 推送 beta 内容到远程 main 分支               ║"
    echo "║  8. 发布测试版 (指定分支, 默认 beta)             ║"
    echo "║  9. 构建 FFI 库并部署到 Swallowdesk 本地开发     ║"
    echo "║ 10. 本地编译 FFI 产物 (fabric.h+二进制→dist/)    ║"
    echo "║  0. 退出                                         ║"
    echo "╚══════════════════════════════════════════════════╝"
    echo ""
}

# 主程序
main() {
    check_git_status

    while true; do
        show_menu
        read -p "请选择操作 (0-10): " choice

        case $choice in
            1)
                push_to_github
                ;;
            2)
                create_release
                ;;
            3)
                download_latest
                ;;
            4)
                clean_actions
                ;;
            5)
                delete_tag
                ;;
            6)
                rerun_latest_action
                ;;
            7)
                merge_beta_to_main
                ;;
            8)
                create_beta_release
                ;;
            9)
                build_ffi_for_swallowdesk
                ;;
            10)
                build_ffi_local
                ;;
            0)
                echo_info "再见!"
                exit 0
                ;;
            *)
                echo_error "无效选择，请输入 0-10"
                ;;
        esac

        echo ""
        read -p "按 Enter 继续..." dummy
    done
}

# 仅在直接执行时进入交互主循环；被 source（测试）时不启动
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    main
fi
