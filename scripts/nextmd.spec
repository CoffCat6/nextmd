# NextMD rpm spec（由 scripts/package-rpm.sh 从此模板生成）
Name:           nextmd
Version:        @VERSION@
Release:        1%{?dist}
Summary:        本地优先、GPU 加速、中文友好的所见即所得 Markdown 编辑器
License:        MIT OR Apache-2.0
URL:            https://github.com/CoffCat/nextmd
AutoReqProv:    no

%description
基于 Rust + GPUI（Zed 同款 GPU 渲染框架）的块级 WYSIWYG Markdown 编辑器。
支持双栏实时预览、GFM 表格、本地图片、代码高亮、PDF/HTML/DOCX 导出、
AI 续写与润色。

%prep

%build

%install
mkdir -p %{buildroot}%{_bindir} %{buildroot}%{_datadir}/applications %{buildroot}%{_datadir}/icons/hicolor/scalable/apps
install -m 755 %{_topdir}/SOURCES/nextmd %{buildroot}%{_bindir}/nextmd
install -m 644 %{_topdir}/SOURCES/nextmd.desktop %{buildroot}%{_datadir}/applications/nextmd.desktop
install -m 644 %{_topdir}/SOURCES/nextmd.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/nextmd.svg

%files
%{_bindir}/nextmd
%{_datadir}/applications/nextmd.desktop
%{_datadir}/icons/hicolor/scalable/apps/nextmd.svg

%changelog
