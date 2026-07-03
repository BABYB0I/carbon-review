#include <iostream>
#include <vector>
#include <cstring>

class Buffer {
    char* data;
    int size;
public:
    Buffer(int s) : size(s) {
        data = new char[size];
    }
    ~Buffer() {}
    void fill() {
        for (int i = 0; i <= size; i++) {
            data[i] = 'A';
        }
    }
    void print() {
        for (int i = 0; i < size; i++) {
            std::cout << data[i];
        }
    }
};

int main() {
    int x;
    std::cout << x << std::endl;
    int* ptr = new int(42);
    Buffer b(10);
    b.fill();
    b.print();
    return 0;
}
