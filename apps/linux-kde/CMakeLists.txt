cmake_minimum_required(VERSION 3.20)
project(universal-photobackup-kde LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(Qt6 REQUIRED COMPONENTS Core Gui Qml Quick QuickControls2)

qt_add_executable(universal-photobackup-kde
    src/main.cpp
)

qt_add_qml_module(universal-photobackup-kde
    URI UniversalPhotoBackup
    VERSION 1.0
    QML_FILES
        src/Main.qml
)

target_link_libraries(universal-photobackup-kde PRIVATE
    Qt6::Core
    Qt6::Gui
    Qt6::Qml
    Qt6::Quick
    Qt6::QuickControls2
)
